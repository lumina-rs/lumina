//! State interpolation for smooth rendering between physics ticks.
//!
//! This module provides types for interpolating visual state between
//! simulation ticks, enabling smooth 120fps+ rendering even with a
//! fixed 240Hz simulation rate.

use crate::backend::buffers::QuadInstance;

/// Interpolatable state for a single quad.
///
/// Stores the previous and current state to enable smooth interpolation
/// between physics ticks during rendering.
#[derive(Debug, Clone, Copy)]
pub struct InterpolatedQuad {
    /// Previous tick state
    pub prev: QuadState,
    /// Current tick state
    pub current: QuadState,
}

/// The interpolatable properties of a quad.
///
/// Only properties that change during animation are stored here.
/// Static properties like corner radii and border settings are
/// applied directly without interpolation.
#[derive(Debug, Clone, Copy, Default)]
pub struct QuadState {
    /// Position [x, y] in pixels
    pub position: [f32; 2],
    /// Size [width, height] in pixels
    pub size: [f32; 2],
    /// Opacity (alpha channel)
    pub opacity: f32,
    /// Rotation angle in radians
    pub rotation: f32,
}

impl QuadState {
    /// Creates a new quad state.
    pub const fn new(position: [f32; 2], size: [f32; 2], opacity: f32, rotation: f32) -> Self {
        Self {
            position,
            size,
            opacity,
            rotation,
        }
    }

    /// Linearly interpolates between two quad states.
    ///
    /// # Arguments
    /// * `other` - The target state to interpolate towards
    /// * `alpha` - Interpolation factor (0.0 = self, 1.0 = other)
    #[inline]
    pub fn lerp(&self, other: &Self, alpha: f32) -> Self {
        Self {
            position: [
                lerp(self.position[0], other.position[0], alpha),
                lerp(self.position[1], other.position[1], alpha),
            ],
            size: [
                lerp(self.size[0], other.size[0], alpha),
                lerp(self.size[1], other.size[1], alpha),
            ],
            opacity: lerp(self.opacity, other.opacity, alpha),
            rotation: lerp_angle(self.rotation, other.rotation, alpha),
        }
    }
}

impl InterpolatedQuad {
    /// Creates a new interpolated quad with identical prev and current state.
    pub const fn new(state: QuadState) -> Self {
        Self {
            prev: state,
            current: state,
        }
    }

    /// Advances to the next tick, moving current to prev and setting new current.
    #[inline]
    pub fn advance(&mut self, new_state: QuadState) {
        self.prev = self.current;
        self.current = new_state;
    }

    /// Interpolates between prev and current based on alpha.
    ///
    /// # Arguments
    /// * `alpha` - Interpolation factor from Engine::update() (0.0-1.0)
    #[inline]
    pub fn interpolate(&self, alpha: f32) -> QuadState {
        self.prev.lerp(&self.current, alpha)
    }

    /// Applies the interpolated state to a QuadInstance.
    ///
    /// This takes a base QuadInstance (with static properties) and updates
    /// the interpolatable properties based on the alpha value.
    ///
    /// Note: The 2D rotation is converted to a quaternion (rotation around Z axis).
    #[inline]
    pub fn apply_to_instance(&self, instance: &mut QuadInstance, alpha: f32) {
        let state = self.interpolate(alpha);
        instance.position[0] = state.position[0];
        instance.position[1] = state.position[1];
        // z position is preserved from base instance
        instance.size = state.size;
        instance.opacity *= state.opacity;
        // Convert 2D rotation (radians around Z) to quaternion
        let half_angle = state.rotation * 0.5;
        instance.rotation = [0.0, 0.0, half_angle.sin(), half_angle.cos()];
    }
}

/// Collection of interpolated quads for a complete scene.
///
/// Manages a list of quads with their interpolation state,
/// making it easy to update physics and render smoothly.
#[derive(Debug, Clone, Default)]
pub struct InterpolatedState {
    /// The interpolated quads
    quads: Vec<InterpolatedQuad>,
    /// Base instances with static properties
    base_instances: Vec<QuadInstance>,
    /// Output buffer for interpolated instances
    output_buffer: Vec<QuadInstance>,
}

impl InterpolatedState {
    /// Creates a new empty interpolated state.
    pub fn new() -> Self {
        Self::default()
    }

    /// Creates interpolated state with pre-allocated capacity.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            quads: Vec::with_capacity(capacity),
            base_instances: Vec::with_capacity(capacity),
            output_buffer: Vec::with_capacity(capacity),
        }
    }

    /// Returns the number of quads.
    #[inline]
    pub fn len(&self) -> usize {
        self.quads.len()
    }

    /// Returns true if there are no quads.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.quads.is_empty()
    }

    /// Clears all quads.
    pub fn clear(&mut self) {
        self.quads.clear();
        self.base_instances.clear();
        self.output_buffer.clear();
    }

    /// Adds a quad with its base instance and initial state.
    pub fn push(&mut self, base_instance: QuadInstance, initial_state: QuadState) {
        self.quads.push(InterpolatedQuad::new(initial_state));
        self.base_instances.push(base_instance);
    }

    /// Gets a mutable reference to a quad's interpolation state.
    #[inline]
    pub fn get_mut(&mut self, index: usize) -> Option<&mut InterpolatedQuad> {
        self.quads.get_mut(index)
    }

    /// Gets a reference to a quad's interpolation state.
    #[inline]
    pub fn get(&self, index: usize) -> Option<&InterpolatedQuad> {
        self.quads.get(index)
    }

    /// Advances all quads to the next physics tick.
    ///
    /// Call this once per simulation tick, providing the new state for each quad.
    pub fn advance_all<F>(&mut self, mut state_fn: F)
    where
        F: FnMut(usize, &QuadState) -> QuadState,
    {
        for (i, quad) in self.quads.iter_mut().enumerate() {
            let new_state = state_fn(i, &quad.current);
            quad.advance(new_state);
        }
    }

    /// Gets a mutable reference to a base instance.
    #[inline]
    pub fn base_instance_mut(&mut self, index: usize) -> Option<&mut QuadInstance> {
        self.base_instances.get_mut(index)
    }

    /// Generates interpolated instances for rendering.
    ///
    /// # Arguments
    /// * `alpha` - Interpolation factor from Engine::update() (0.0-1.0)
    ///
    /// # Returns
    /// A slice of QuadInstances ready for rendering
    pub fn render(&mut self, alpha: f32) -> &[QuadInstance] {
        self.output_buffer.clear();
        self.output_buffer
            .extend(self.base_instances.iter().cloned());

        for (i, quad) in self.quads.iter().enumerate() {
            if i < self.output_buffer.len() {
                quad.apply_to_instance(&mut self.output_buffer[i], alpha);
            }
        }

        &self.output_buffer
    }

    /// Returns an iterator over the quads and their base instances.
    pub fn iter(&self) -> impl Iterator<Item = (&InterpolatedQuad, &QuadInstance)> {
        self.quads.iter().zip(self.base_instances.iter())
    }

    /// Returns a mutable iterator over the quads and their base instances.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&mut InterpolatedQuad, &mut QuadInstance)> {
        self.quads.iter_mut().zip(self.base_instances.iter_mut())
    }
}

/// Linear interpolation between two values.
#[inline]
fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

/// Interpolates between two angles, handling wrap-around.
#[inline]
fn lerp_angle(a: f32, b: f32, t: f32) -> f32 {
    use std::f32::consts::PI;
    let mut diff = b - a;

    // Wrap to [-PI, PI]
    while diff > PI {
        diff -= 2.0 * PI;
    }
    while diff < -PI {
        diff += 2.0 * PI;
    }

    a + diff * t
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_quad_state_lerp() {
        let a = QuadState::new([0.0, 0.0], [100.0, 100.0], 1.0, 0.0);
        let b = QuadState::new([100.0, 50.0], [200.0, 150.0], 0.5, 1.0);

        let mid = a.lerp(&b, 0.5);
        assert!((mid.position[0] - 50.0).abs() < 0.001);
        assert!((mid.position[1] - 25.0).abs() < 0.001);
        assert!((mid.size[0] - 150.0).abs() < 0.001);
        assert!((mid.size[1] - 125.0).abs() < 0.001);
        assert!((mid.opacity - 0.75).abs() < 0.001);
        assert!((mid.rotation - 0.5).abs() < 0.001);
    }

    #[test]
    fn test_interpolated_quad_advance() {
        let initial = QuadState::new([0.0, 0.0], [100.0, 100.0], 1.0, 0.0);
        let mut quad = InterpolatedQuad::new(initial);

        let next = QuadState::new([10.0, 10.0], [100.0, 100.0], 1.0, 0.0);
        quad.advance(next);

        assert!((quad.prev.position[0] - 0.0).abs() < 0.001);
        assert!((quad.current.position[0] - 10.0).abs() < 0.001);
    }

    #[test]
    fn test_interpolated_state_render() {
        let mut state = InterpolatedState::new();

        let base = QuadInstance::new();
        let initial = QuadState::new([0.0, 0.0], [100.0, 100.0], 1.0, 0.0);
        state.push(base, initial);

        // Advance to new position
        state.advance_all(|_, _| QuadState::new([100.0, 100.0], [100.0, 100.0], 1.0, 0.0));

        // Render at alpha 0.5
        let instances = state.render(0.5);
        assert_eq!(instances.len(), 1);
        assert!((instances[0].position[0] - 50.0).abs() < 0.001);
        assert!((instances[0].position[1] - 50.0).abs() < 0.001);
    }

    #[test]
    fn test_lerp_angle_wrapping() {
        use std::f32::consts::PI;

        // Test that we take the short path around the circle
        let result = lerp_angle(0.1, -0.1, 0.5);
        assert!((result - 0.0).abs() < 0.001);

        // Test wrapping from near PI to near -PI
        let result = lerp_angle(PI - 0.1, -PI + 0.1, 0.5);
        // Should interpolate through PI, not through 0
        assert!((result.abs() - PI).abs() < 0.001);
    }
}
