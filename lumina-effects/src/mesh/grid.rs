//! Deformable mesh grid for window effects.

use super::spring::Spring;
use super::{DEFAULT_DAMPING, DEFAULT_RESOLUTION, DEFAULT_SETTLE_THRESHOLD, DEFAULT_SPRING_K};
use glam::Vec2;
use lumina::Rect;

/// A deformable mesh grid for window effects.
///
/// The grid divides a window into an NxN array of vertices connected
/// by springs. Vertices can be moved (e.g., by dragging) and the spring
/// system will propagate the deformation naturally.
///
/// # Physics Model
///
/// Uses Verlet integration for stability:
/// 1. Apply spring forces between connected vertices
/// 2. Apply damping to reduce oscillation
/// 3. Integrate velocities to update positions
///
/// # Example
///
/// ```
/// use lumina::Rect;
/// use lumina_effects::MeshGrid;
/// use glam::Vec2;
///
/// let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);
/// let mut grid = MeshGrid::new(bounds, 8);
///
/// // Move top-left corner
/// grid.set_vertex(0, 0, Vec2::new(-10.0, -10.0));
///
/// // Simulate physics
/// grid.apply_spring_forces(8.0);
/// grid.apply_damping(4.0);
/// grid.integrate(1.0 / 60.0);
/// ```
#[derive(Debug, Clone)]
pub struct MeshGrid {
    /// Grid width (number of vertices horizontally)
    width: usize,
    /// Grid height (number of vertices vertically)
    height: usize,
    /// Current vertex positions (relative to rest positions)
    vertices: Vec<Vec2>,
    /// Rest positions (where vertices want to return to)
    rest_positions: Vec<Vec2>,
    /// Vertex velocities
    velocities: Vec<Vec2>,
    /// Spring connections
    springs: Vec<Spring>,
    /// Window bounds this grid represents
    bounds: Rect,
    /// Whether any vertex is pinned (not affected by physics)
    pinned: Vec<bool>,
}

impl MeshGrid {
    /// Create a new mesh grid for the given window bounds.
    ///
    /// The `resolution` parameter sets the grid size (NxN vertices).
    /// Higher values give smoother deformation but cost more CPU.
    ///
    /// Recommended values:
    /// - 4-6: Subtle wobble, very fast
    /// - 8: Good balance (default)
    /// - 12-16: Very smooth, more expensive
    pub fn new(bounds: Rect, resolution: usize) -> Self {
        let resolution = resolution.max(2); // Minimum 2x2 grid
        let width = resolution;
        let height = resolution;
        let vertex_count = width * height;

        // Calculate rest positions
        let mut rest_positions = Vec::with_capacity(vertex_count);
        let cell_width = bounds.width / (width - 1) as f32;
        let cell_height = bounds.height / (height - 1) as f32;

        for y in 0..height {
            for x in 0..width {
                let pos = Vec2::new(
                    bounds.x + x as f32 * cell_width,
                    bounds.y + y as f32 * cell_height,
                );
                rest_positions.push(pos);
            }
        }

        // Current positions start at rest
        let vertices = rest_positions.clone();
        let velocities = vec![Vec2::ZERO; vertex_count];
        let pinned = vec![false; vertex_count];

        // Create spring connections (horizontal, vertical, diagonal)
        let mut springs = Vec::new();

        for y in 0..height {
            for x in 0..width {
                let idx = y * width + x;

                // Horizontal spring (to right neighbor)
                if x + 1 < width {
                    let right_idx = idx + 1;
                    let rest_len = (rest_positions[right_idx] - rest_positions[idx]).length();
                    springs.push(Spring::new(idx, right_idx, rest_len));
                }

                // Vertical spring (to bottom neighbor)
                if y + 1 < height {
                    let bottom_idx = idx + width;
                    let rest_len = (rest_positions[bottom_idx] - rest_positions[idx]).length();
                    springs.push(Spring::new(idx, bottom_idx, rest_len));
                }

                // Diagonal springs for stability (optional but recommended)
                // Bottom-right diagonal
                if x + 1 < width && y + 1 < height {
                    let diag_idx = (y + 1) * width + (x + 1);
                    let rest_len = (rest_positions[diag_idx] - rest_positions[idx]).length();
                    springs.push(Spring::new(idx, diag_idx, rest_len));
                }

                // Bottom-left diagonal
                if x > 0 && y + 1 < height {
                    let diag_idx = (y + 1) * width + (x - 1);
                    let rest_len = (rest_positions[diag_idx] - rest_positions[idx]).length();
                    springs.push(Spring::new(idx, diag_idx, rest_len));
                }
            }
        }

        Self {
            width,
            height,
            vertices,
            rest_positions,
            velocities,
            springs,
            bounds,
            pinned,
        }
    }

    /// Create a grid with default resolution.
    pub fn with_default_resolution(bounds: Rect) -> Self {
        Self::new(bounds, DEFAULT_RESOLUTION)
    }

    /// Get the grid resolution (width, height).
    #[inline]
    pub fn resolution(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// Get the total vertex count.
    #[inline]
    pub fn vertex_count(&self) -> usize {
        self.width * self.height
    }

    /// Get the spring count.
    #[inline]
    pub fn spring_count(&self) -> usize {
        self.springs.len()
    }

    /// Get the current bounds.
    #[inline]
    pub fn bounds(&self) -> Rect {
        self.bounds
    }

    /// Convert grid coordinates to vertex index.
    #[inline]
    pub fn vertex_index(&self, x: usize, y: usize) -> usize {
        debug_assert!(x < self.width && y < self.height);
        y * self.width + x
    }

    /// Get vertex position at grid coordinates.
    #[inline]
    pub fn vertex(&self, x: usize, y: usize) -> Vec2 {
        self.vertices[self.vertex_index(x, y)]
    }

    /// Get vertex position by index.
    #[inline]
    pub fn vertex_by_index(&self, index: usize) -> Vec2 {
        self.vertices[index]
    }

    /// Get rest position at grid coordinates.
    #[inline]
    pub fn rest_position(&self, x: usize, y: usize) -> Vec2 {
        self.rest_positions[self.vertex_index(x, y)]
    }

    /// Get velocity at grid coordinates.
    #[inline]
    pub fn velocity(&self, x: usize, y: usize) -> Vec2 {
        self.velocities[self.vertex_index(x, y)]
    }

    /// Set vertex position at grid coordinates.
    pub fn set_vertex(&mut self, x: usize, y: usize, pos: Vec2) {
        let idx = self.vertex_index(x, y);
        self.vertices[idx] = pos;
    }

    /// Set vertex position by index.
    pub fn set_vertex_by_index(&mut self, index: usize, pos: Vec2) {
        self.vertices[index] = pos;
    }

    /// Add velocity to a vertex.
    pub fn add_velocity(&mut self, x: usize, y: usize, vel: Vec2) {
        let idx = self.vertex_index(x, y);
        self.velocities[idx] += vel;
    }

    /// Pin a vertex (won't be affected by physics).
    pub fn pin_vertex(&mut self, x: usize, y: usize) {
        let idx = self.vertex_index(x, y);
        self.pinned[idx] = true;
    }

    /// Unpin a vertex.
    pub fn unpin_vertex(&mut self, x: usize, y: usize) {
        let idx = self.vertex_index(x, y);
        self.pinned[idx] = false;
    }

    /// Unpin all vertices.
    pub fn unpin_all(&mut self) {
        self.pinned.fill(false);
    }

    /// Check if a vertex is pinned.
    pub fn is_pinned(&self, x: usize, y: usize) -> bool {
        self.pinned[self.vertex_index(x, y)]
    }

    /// Find the nearest vertex to a position.
    ///
    /// Returns (x, y) grid coordinates of the nearest vertex.
    pub fn nearest_vertex(&self, pos: Vec2) -> (usize, usize) {
        let mut best_dist = f32::MAX;
        let mut best = (0, 0);

        for y in 0..self.height {
            for x in 0..self.width {
                let vertex_pos = self.vertex(x, y);
                let dist = (vertex_pos - pos).length_squared();
                if dist < best_dist {
                    best_dist = dist;
                    best = (x, y);
                }
            }
        }

        best
    }

    /// Apply spring forces between connected vertices.
    ///
    /// Higher `spring_k` values make springs stiffer (faster return to rest).
    pub fn apply_spring_forces(&mut self, spring_k: f32) {
        // Collect forces first to avoid borrow issues
        let mut forces = vec![Vec2::ZERO; self.vertex_count()];

        for spring in &self.springs {
            let pos_a = self.vertices[spring.a];
            let pos_b = self.vertices[spring.b];
            let delta = pos_b - pos_a;
            let current_len = delta.length();

            if current_len < 0.0001 {
                continue; // Avoid division by zero
            }

            let direction = delta / current_len;
            let force_magnitude = spring.force(current_len, spring_k);
            let force = direction * force_magnitude;

            if !self.pinned[spring.a] {
                forces[spring.a] += force;
            }
            if !self.pinned[spring.b] {
                forces[spring.b] -= force;
            }
        }

        // Also apply force toward rest position (weak anchor)
        let anchor_k = spring_k * 0.1;
        for (((force, pinned), rest), vertex) in forces
            .iter_mut()
            .zip(self.pinned.iter())
            .zip(self.rest_positions.iter())
            .zip(self.vertices.iter())
        {
            if !pinned {
                let to_rest = *rest - *vertex;
                *force += to_rest * anchor_k;
            }
        }

        // Apply forces as acceleration (assuming mass = 1)
        for ((velocity, force), pinned) in self
            .velocities
            .iter_mut()
            .zip(forces.iter())
            .zip(self.pinned.iter())
        {
            if !pinned {
                *velocity += *force;
            }
        }
    }

    /// Apply damping to reduce oscillation.
    ///
    /// Higher values cause faster energy loss.
    pub fn apply_damping(&mut self, damping: f32) {
        let factor = (-damping).exp(); // Exponential decay per frame
        for vel in &mut self.velocities {
            *vel *= factor;
        }
    }

    /// Integrate velocities to update positions (semi-implicit Euler).
    pub fn integrate(&mut self, dt: f32) {
        for i in 0..self.vertex_count() {
            if !self.pinned[i] {
                self.vertices[i] += self.velocities[i] * dt;
            }
        }
    }

    /// Check if the grid has settled (all velocities below threshold).
    pub fn is_settled(&self, threshold: f32) -> bool {
        let threshold_sq = threshold * threshold;
        self.velocities
            .iter()
            .all(|v| v.length_squared() < threshold_sq)
    }

    /// Check if settled with default threshold.
    pub fn is_settled_default(&self) -> bool {
        self.is_settled(DEFAULT_SETTLE_THRESHOLD)
    }

    /// Reset all vertices to rest positions.
    pub fn reset(&mut self) {
        self.vertices.copy_from_slice(&self.rest_positions);
        self.velocities.fill(Vec2::ZERO);
        self.pinned.fill(false);
    }

    /// Update rest positions when window moves/resizes.
    pub fn update_bounds(&mut self, new_bounds: Rect) {
        let old_bounds = self.bounds;
        self.bounds = new_bounds;

        // Calculate how each vertex should move relative to the new bounds
        let scale_x = new_bounds.width / old_bounds.width;
        let scale_y = new_bounds.height / old_bounds.height;
        let offset = Vec2::new(
            new_bounds.x - old_bounds.x,
            new_bounds.y - old_bounds.y,
        );

        for i in 0..self.vertex_count() {
            // Update rest position
            let local_x = (self.rest_positions[i].x - old_bounds.x) * scale_x;
            let local_y = (self.rest_positions[i].y - old_bounds.y) * scale_y;
            self.rest_positions[i] = Vec2::new(
                new_bounds.x + local_x,
                new_bounds.y + local_y,
            );

            // Move current position by the same offset (keeps relative deformation)
            self.vertices[i] += offset;
        }

        // Update spring rest lengths
        for spring in &mut self.springs {
            let rest_len = (self.rest_positions[spring.b] - self.rest_positions[spring.a]).length();
            spring.rest_length = rest_len;
        }
    }

    /// Get the maximum deformation (distance from rest position).
    pub fn max_deformation(&self) -> f32 {
        self.vertices
            .iter()
            .zip(self.rest_positions.iter())
            .map(|(v, r)| (*v - *r).length())
            .fold(0.0, f32::max)
    }

    /// Clamp all vertices to maximum deformation from rest.
    pub fn clamp_deformation(&mut self, max_dist: f32) {
        for i in 0..self.vertex_count() {
            if self.pinned[i] {
                continue;
            }
            let to_vertex = self.vertices[i] - self.rest_positions[i];
            let dist = to_vertex.length();
            if dist > max_dist {
                let clamped = to_vertex * (max_dist / dist);
                self.vertices[i] = self.rest_positions[i] + clamped;
            }
        }
    }

    /// Run a full physics step with default parameters.
    pub fn step(&mut self, dt: f32) {
        self.step_with_params(dt, DEFAULT_SPRING_K, DEFAULT_DAMPING);
    }

    /// Run a full physics step with custom parameters.
    pub fn step_with_params(&mut self, dt: f32, spring_k: f32, damping: f32) {
        self.apply_spring_forces(spring_k);
        self.apply_damping(damping);
        self.integrate(dt);
    }

    /// Get all vertices as a slice.
    pub fn vertices(&self) -> &[Vec2] {
        &self.vertices
    }

    /// Get all rest positions as a slice.
    pub fn rest_positions(&self) -> &[Vec2] {
        &self.rest_positions
    }

    /// Get all springs as a slice.
    pub fn springs(&self) -> &[Spring] {
        &self.springs
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_bounds() -> Rect {
        Rect::new(0.0, 0.0, 100.0, 100.0)
    }

    #[test]
    fn grid_creation() {
        let grid = MeshGrid::new(test_bounds(), 4);
        assert_eq!(grid.resolution(), (4, 4));
        assert_eq!(grid.vertex_count(), 16);
        assert!(grid.spring_count() > 0);
    }

    #[test]
    fn grid_minimum_resolution() {
        let grid = MeshGrid::new(test_bounds(), 1);
        // Should be clamped to 2x2
        assert_eq!(grid.resolution(), (2, 2));
    }

    #[test]
    fn vertex_positions() {
        let grid = MeshGrid::new(test_bounds(), 3);

        // Corner vertices
        assert_eq!(grid.vertex(0, 0), Vec2::new(0.0, 0.0));
        assert_eq!(grid.vertex(2, 0), Vec2::new(100.0, 0.0));
        assert_eq!(grid.vertex(0, 2), Vec2::new(0.0, 100.0));
        assert_eq!(grid.vertex(2, 2), Vec2::new(100.0, 100.0));

        // Center vertex
        assert_eq!(grid.vertex(1, 1), Vec2::new(50.0, 50.0));
    }

    #[test]
    fn set_vertex() {
        let mut grid = MeshGrid::new(test_bounds(), 4);
        let new_pos = Vec2::new(10.0, 20.0);
        grid.set_vertex(1, 1, new_pos);
        assert_eq!(grid.vertex(1, 1), new_pos);
    }

    #[test]
    fn nearest_vertex() {
        let grid = MeshGrid::new(test_bounds(), 3);

        // Near top-left corner
        assert_eq!(grid.nearest_vertex(Vec2::new(5.0, 5.0)), (0, 0));

        // Near center
        assert_eq!(grid.nearest_vertex(Vec2::new(48.0, 52.0)), (1, 1));

        // Near bottom-right
        assert_eq!(grid.nearest_vertex(Vec2::new(95.0, 95.0)), (2, 2));
    }

    #[test]
    fn is_settled_at_rest() {
        let grid = MeshGrid::new(test_bounds(), 4);
        assert!(grid.is_settled(0.1));
    }

    #[test]
    fn is_not_settled_with_velocity() {
        let mut grid = MeshGrid::new(test_bounds(), 4);
        grid.add_velocity(1, 1, Vec2::new(10.0, 0.0));
        assert!(!grid.is_settled(0.1));
    }

    #[test]
    fn spring_forces_pull_to_rest() {
        let mut grid = MeshGrid::new(test_bounds(), 3);

        // Displace center vertex
        let rest = grid.rest_position(1, 1);
        grid.set_vertex(1, 1, rest + Vec2::new(20.0, 0.0));

        // Apply spring forces (should pull back)
        grid.apply_spring_forces(8.0);

        // Velocity should point back toward rest
        let vel = grid.velocity(1, 1);
        assert!(vel.x < 0.0, "Velocity should point left toward rest");
    }

    #[test]
    fn damping_reduces_velocity() {
        let mut grid = MeshGrid::new(test_bounds(), 3);
        grid.add_velocity(1, 1, Vec2::new(100.0, 0.0));

        let before = grid.velocity(1, 1).length();
        grid.apply_damping(4.0);
        let after = grid.velocity(1, 1).length();

        assert!(after < before);
    }

    #[test]
    fn pinned_vertex_not_affected() {
        let mut grid = MeshGrid::new(test_bounds(), 3);
        let original = grid.vertex(1, 1);

        grid.pin_vertex(1, 1);
        grid.add_velocity(1, 1, Vec2::new(100.0, 100.0));
        grid.step(1.0 / 60.0);

        // Pinned vertex should not move
        assert_eq!(grid.vertex(1, 1), original);
    }

    #[test]
    fn reset_restores_rest_positions() {
        let mut grid = MeshGrid::new(test_bounds(), 3);

        // Disturb the grid
        grid.set_vertex(1, 1, Vec2::new(999.0, 999.0));
        grid.add_velocity(1, 1, Vec2::new(100.0, 100.0));
        grid.pin_vertex(0, 0);

        grid.reset();

        // Should be back to rest
        assert_eq!(grid.vertex(1, 1), grid.rest_position(1, 1));
        assert_eq!(grid.velocity(1, 1), Vec2::ZERO);
        assert!(!grid.is_pinned(0, 0));
    }

    #[test]
    fn clamp_deformation() {
        let mut grid = MeshGrid::new(test_bounds(), 3);
        let rest = grid.rest_position(1, 1);

        // Move vertex far from rest
        grid.set_vertex(1, 1, rest + Vec2::new(100.0, 0.0));

        // Clamp to max 20
        grid.clamp_deformation(20.0);

        let deformation = (grid.vertex(1, 1) - rest).length();
        assert!((deformation - 20.0).abs() < 0.01);
    }

    #[test]
    fn max_deformation() {
        let mut grid = MeshGrid::new(test_bounds(), 3);

        // At rest, deformation should be 0
        assert!(grid.max_deformation() < 0.01);

        // Move one vertex
        let rest = grid.rest_position(1, 1);
        grid.set_vertex(1, 1, rest + Vec2::new(30.0, 40.0)); // distance = 50

        assert!((grid.max_deformation() - 50.0).abs() < 0.01);
    }

    #[test]
    fn update_bounds_moves_vertices() {
        let mut grid = MeshGrid::new(test_bounds(), 3);

        let new_bounds = Rect::new(100.0, 100.0, 100.0, 100.0);
        grid.update_bounds(new_bounds);

        // Corner should have moved
        assert_eq!(grid.vertex(0, 0), Vec2::new(100.0, 100.0));
        assert_eq!(grid.vertex(2, 2), Vec2::new(200.0, 200.0));
    }
}
