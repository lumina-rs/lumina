//! Interaction ripple effect system.
//!
//! Provides Material Design-style radial ink splash effects that originate
//! from pointer event coordinates. Ripples expand outward from the click point,
//! are clipped to the element's shape via the SDF mask, and fade out on release.
//!
//! Also supports Windows Fluent "reveal highlight" — a cursor-tracking radial
//! light that follows the pointer continuously on hover.
//!
//! # Architecture
//!
//! Ripple state is stored per-view (by stable key) in the [`InteractionContext`](crate::layout::InteractionContext).
//! On each frame tick, progress is advanced and completed ripples are removed.
//! During quad generation, active ripple data is injected into the material
//! so the SDF shader can composite the effect.

use crate::api::Color;

/// Maximum number of concurrent ripples per view.
///
/// When a new ripple would exceed this limit, the oldest is immediately completed.
pub const MAX_RIPPLES_PER_VIEW: usize = 3;

/// Duration for a ripple to fully expand (in seconds).
const EXPAND_DURATION: f32 = 0.45;

/// Duration for a ripple to fade out after release (in seconds).
const FADE_DURATION: f32 = 0.3;

/// A single ripple instance on a view.
///
/// Created on `PointerDown`, transitions through expansion and fade phases.
#[derive(Debug, Clone)]
pub struct RippleInstance {
    /// Normalized position within the view (0.0–1.0).
    pub origin: [f32; 2],
    /// Animation progress (0.0 = just started, 1.0 = fully expanded).
    pub progress: f32,
    /// Whether the pointer has been released (triggers fade phase).
    pub released: bool,
    /// Fade progress (0.0 = fully visible, 1.0 = fully faded).
    /// Only advances after `released` is true AND `progress` reaches hold threshold.
    pub fade: f32,
    /// Ripple overlay color (typically `text_color.with_alpha(0.12)`).
    pub color: Color,
}

impl RippleInstance {
    /// Creates a new ripple at the given normalized position.
    pub fn new(origin: [f32; 2], color: Color) -> Self {
        Self {
            origin,
            progress: 0.0,
            released: false,
            fade: 0.0,
            color,
        }
    }

    /// Returns true if the ripple is fully complete and should be removed.
    pub fn is_complete(&self) -> bool {
        self.released && self.fade >= 1.0
    }

    /// Advances the ripple animation by the given delta time (in seconds).
    pub fn tick(&mut self, dt: f32) {
        // Expand phase: progress 0 → 1 over EXPAND_DURATION
        if self.progress < 1.0 {
            self.progress = (self.progress + dt / EXPAND_DURATION).min(1.0);
        }

        // Fade phase: only after released and at least 60% expanded
        if self.released && self.progress >= 0.6 {
            self.fade = (self.fade + dt / FADE_DURATION).min(1.0);
        }
    }

    /// Returns the effective opacity (0.0–1.0) accounting for fade.
    pub fn opacity(&self) -> f32 {
        1.0 - self.fade
    }
}

/// Reveal highlight state for a view (Windows Fluent style).
///
/// A soft radial gradient that follows the pointer position on hover.
/// Single instance per view, no stacking.
#[derive(Debug, Clone)]
pub struct RevealState {
    /// Current pointer position in normalized view coordinates (0.0–1.0).
    pub position: [f32; 2],
    /// Current opacity (fades in on hover, out on leave).
    pub opacity: f32,
    /// Whether the pointer is currently over the view.
    pub active: bool,
    /// Reveal overlay color.
    pub color: Color,
}

impl RevealState {
    /// Creates a new reveal state with the given color.
    pub fn new(color: Color) -> Self {
        Self {
            position: [0.5, 0.5],
            opacity: 0.0,
            active: false,
            color,
        }
    }

    /// Advances the reveal animation by the given delta time (in seconds).
    pub fn tick(&mut self, dt: f32) {
        let target = if self.active { 1.0 } else { 0.0 };
        let speed = 8.0; // Fast fade in/out
        let diff = target - self.opacity;
        self.opacity = (self.opacity + diff * speed * dt).clamp(0.0, 1.0);
    }

    /// Returns true if the reveal is invisible and inactive (can be cleaned up).
    pub fn is_idle(&self) -> bool {
        !self.active && self.opacity < 0.001
    }
}

/// Manages ripple instances for a single view.
#[derive(Debug, Clone, Default)]
pub struct ViewRipples {
    /// Active ripple instances (newest last).
    pub ripples: Vec<RippleInstance>,
}

impl ViewRipples {
    /// Creates a new ripple at the given normalized position.
    ///
    /// If the maximum number of ripples is exceeded, the oldest is completed.
    pub fn add(&mut self, origin: [f32; 2], color: Color) {
        // Evict oldest if at capacity
        while self.ripples.len() >= MAX_RIPPLES_PER_VIEW {
            self.ripples.remove(0);
        }
        self.ripples.push(RippleInstance::new(origin, color));
    }

    /// Marks all unreleased ripples as released.
    pub fn release_all(&mut self) {
        for ripple in &mut self.ripples {
            ripple.released = true;
        }
    }

    /// Advances all ripples and removes completed ones.
    pub fn tick(&mut self, dt: f32) {
        for ripple in &mut self.ripples {
            ripple.tick(dt);
        }
        self.ripples.retain(|r| !r.is_complete());
    }

    /// Returns true if there are no active ripples.
    pub fn is_empty(&self) -> bool {
        self.ripples.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ripple_lifecycle() {
        let mut ripple = RippleInstance::new([0.5, 0.5], Color::WHITE.with_alpha(0.12));

        // Should start at zero progress
        assert_eq!(ripple.progress, 0.0);
        assert!(!ripple.released);
        assert!(!ripple.is_complete());

        // Advance halfway through expansion
        ripple.tick(EXPAND_DURATION / 2.0);
        assert!((ripple.progress - 0.5).abs() < 0.01);
        assert!(!ripple.is_complete());

        // Release the pointer
        ripple.released = true;

        // Advance to 60% (fade threshold)
        ripple.tick(EXPAND_DURATION * 0.1 + 0.001);
        assert!(ripple.progress >= 0.6);

        // Fade should now be advancing
        let fade_before = ripple.fade;
        ripple.tick(FADE_DURATION / 2.0);
        assert!(ripple.fade > fade_before);

        // Complete the fade
        ripple.tick(FADE_DURATION);
        assert!(ripple.is_complete());
    }

    #[test]
    fn ripple_does_not_fade_before_release() {
        let mut ripple = RippleInstance::new([0.3, 0.7], Color::BLACK.with_alpha(0.1));

        // Fully expand without releasing
        ripple.tick(EXPAND_DURATION * 2.0);
        assert_eq!(ripple.progress, 1.0);
        assert_eq!(ripple.fade, 0.0); // No fade because not released
        assert!(!ripple.is_complete());
    }

    #[test]
    fn view_ripples_eviction() {
        let mut vr = ViewRipples::default();
        let color = Color::WHITE.with_alpha(0.12);

        // Add maximum ripples
        for i in 0..MAX_RIPPLES_PER_VIEW {
            vr.add([i as f32 * 0.1, 0.5], color);
        }
        assert_eq!(vr.ripples.len(), MAX_RIPPLES_PER_VIEW);

        // Adding one more should evict the oldest
        vr.add([0.9, 0.9], color);
        assert_eq!(vr.ripples.len(), MAX_RIPPLES_PER_VIEW);
        // The oldest (origin [0.0, 0.5]) should be gone
        assert!((vr.ripples[0].origin[0] - 0.1).abs() < 0.01);
    }

    #[test]
    fn view_ripples_release_all() {
        let mut vr = ViewRipples::default();
        let color = Color::WHITE.with_alpha(0.12);
        vr.add([0.1, 0.2], color);
        vr.add([0.3, 0.4], color);

        vr.release_all();
        assert!(vr.ripples.iter().all(|r| r.released));
    }

    #[test]
    fn view_ripples_tick_removes_complete() {
        let mut vr = ViewRipples::default();
        let color = Color::WHITE.with_alpha(0.12);
        vr.add([0.5, 0.5], color);
        vr.release_all();

        // Tick enough to complete the ripple
        vr.tick(EXPAND_DURATION + FADE_DURATION + 1.0);
        assert!(vr.is_empty());
    }

    #[test]
    fn reveal_state_lifecycle() {
        let mut reveal = RevealState::new(Color::WHITE.with_alpha(0.08));

        // Should start idle
        assert!(reveal.is_idle());

        // Activate
        reveal.active = true;
        reveal.tick(0.5);
        assert!(reveal.opacity > 0.0);

        // Deactivate
        reveal.active = false;
        reveal.tick(1.0);
        assert!(reveal.opacity < 0.01);
        assert!(reveal.is_idle());
    }
}
