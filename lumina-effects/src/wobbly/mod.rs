//! Wobbly windows effect.
//!
//! Classic Compiz-style window deformation during drag operations.

mod physics;

use crate::mesh::MeshGrid;
use glam::Vec2;
use lumina::effects::{
    EffectId, EffectOutput, EffectTrigger, EffectTriggerKind, WindowEffect,
};
use lumina::{QuadInstance, Rect};

/// Wobbly windows effect configuration.
#[derive(Debug, Clone)]
pub struct WobblyConfig {
    /// Grid resolution (NxN vertices). Default: 8
    pub grid_resolution: usize,
    /// Spring stiffness (higher = faster return). Default: 8.0
    pub spring_k: f32,
    /// Damping factor (higher = faster settle). Default: 4.0
    pub damping: f32,
    /// Maximum vertex displacement from rest. Default: 50.0
    pub max_deformation: f32,
    /// Velocity threshold for settling. Default: 0.1
    pub settle_threshold: f32,
}

impl Default for WobblyConfig {
    fn default() -> Self {
        Self {
            grid_resolution: 8,
            spring_k: 8.0,
            damping: 4.0,
            max_deformation: 50.0,
            settle_threshold: 0.1,
        }
    }
}

/// Wobbly windows effect.
///
/// Deforms the window mesh when dragging, creating a jelly-like wobble
/// that settles back to the original shape.
pub struct WobblyEffect {
    mesh: MeshGrid,
    config: WobblyConfig,
    /// Currently grabbed vertex (grid coordinates)
    grabbed: Option<(usize, usize)>,
    /// Last known cursor position
    cursor_pos: Vec2,
    /// Whether effect is active
    active: bool,
    /// Window bounds
    bounds: Rect,
}

impl WobblyEffect {
    /// Create a new wobbly effect with the given configuration.
    pub fn new(config: WobblyConfig) -> Self {
        // Start with dummy bounds; will be set on first trigger
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mesh = MeshGrid::new(bounds, config.grid_resolution);

        Self {
            mesh,
            config,
            grabbed: None,
            cursor_pos: Vec2::ZERO,
            active: false,
            bounds,
        }
    }

    /// Get the current mesh.
    pub fn mesh(&self) -> &MeshGrid {
        &self.mesh
    }

    /// Get the configuration.
    pub fn config(&self) -> &WobblyConfig {
        &self.config
    }

    fn initialize_for_bounds(&mut self, bounds: Rect) {
        if (self.bounds.width - bounds.width).abs() > 0.1
            || (self.bounds.height - bounds.height).abs() > 0.1
        {
            // Window size changed, recreate mesh
            self.mesh = MeshGrid::new(bounds, self.config.grid_resolution);
        } else {
            // Just position changed, update bounds
            self.mesh.update_bounds(bounds);
        }
        self.bounds = bounds;
    }
}

impl WindowEffect for WobblyEffect {
    fn name(&self) -> &'static str {
        "wobbly"
    }

    fn id(&self) -> EffectId {
        EffectId::Wobbly
    }

    fn trigger_kinds(&self) -> &'static [EffectTriggerKind] {
        &[
            EffectTriggerKind::DragStart,
            EffectTriggerKind::DragMove,
            EffectTriggerKind::DragEnd,
            EffectTriggerKind::Resize,
        ]
    }

    fn on_trigger(&mut self, trigger: EffectTrigger, bounds: Rect) {
        self.initialize_for_bounds(bounds);

        match trigger {
            EffectTrigger::DragStart { position } => {
                self.active = true;
                self.cursor_pos = position;

                // Find and pin the nearest vertex
                let (gx, gy) = self.mesh.nearest_vertex(position);
                self.mesh.pin_vertex(gx, gy);
                self.grabbed = Some((gx, gy));
            }

            EffectTrigger::DragMove { position, velocity } => {
                if let Some((gx, gy)) = self.grabbed {
                    // Move the pinned vertex with the cursor
                    let delta = position - self.cursor_pos;
                    let current = self.mesh.vertex(gx, gy);
                    self.mesh.set_vertex(gx, gy, current + delta);

                    // Add some velocity influence to nearby vertices
                    let vel_scale = 0.02;
                    for dy in -1i32..=1 {
                        for dx in -1i32..=1 {
                            if dx == 0 && dy == 0 {
                                continue;
                            }
                            let nx = gx as i32 + dx;
                            let ny = gy as i32 + dy;
                            let (w, h) = self.mesh.resolution();
                            if nx >= 0 && nx < w as i32 && ny >= 0 && ny < h as i32 {
                                self.mesh
                                    .add_velocity(nx as usize, ny as usize, velocity * vel_scale);
                            }
                        }
                    }
                }
                self.cursor_pos = position;
            }

            EffectTrigger::DragEnd { .. } => {
                // Unpin the grabbed vertex and let the mesh settle
                if let Some((gx, gy)) = self.grabbed.take() {
                    self.mesh.unpin_vertex(gx, gy);
                }
                // Keep active until settled
            }

            EffectTrigger::Resize { delta } => {
                // Resize can cause some wobble
                if delta.length_squared() > 1.0 {
                    self.active = true;
                    // Add velocity to edges based on resize direction
                    let (w, h) = self.mesh.resolution();

                    // Right edge
                    if delta.x.abs() > 0.1 {
                        for y in 0..h {
                            self.mesh
                                .add_velocity(w - 1, y, Vec2::new(delta.x * 0.5, 0.0));
                        }
                    }

                    // Bottom edge
                    if delta.y.abs() > 0.1 {
                        for x in 0..w {
                            self.mesh
                                .add_velocity(x, h - 1, Vec2::new(0.0, delta.y * 0.5));
                        }
                    }
                }
            }

            _ => {}
        }
    }

    fn update(&mut self, dt: f32) -> bool {
        if !self.active {
            return false;
        }

        // Run physics step
        self.mesh
            .step_with_params(dt, self.config.spring_k, self.config.damping);

        // Clamp deformation
        self.mesh.clamp_deformation(self.config.max_deformation);

        // Check if settled (only if not currently grabbed)
        if self.grabbed.is_none() && self.mesh.is_settled(self.config.settle_threshold) {
            self.active = false;
            self.mesh.reset();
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

        // For now, generate deformed quads based on mesh
        // Each mesh cell becomes a quad
        let (w, h) = self.mesh.resolution();

        for base in base_instances {
            // Generate (w-1) * (h-1) quads from mesh cells
            for cy in 0..(h - 1) {
                for cx in 0..(w - 1) {
                    // Get the four corners of this cell
                    let tl = self.mesh.vertex(cx, cy);
                    let tr = self.mesh.vertex(cx + 1, cy);
                    let bl = self.mesh.vertex(cx, cy + 1);
                    let br = self.mesh.vertex(cx + 1, cy + 1);

                    // Calculate center and size of deformed cell
                    let center = (tl + tr + bl + br) * 0.25;
                    let width = ((tr - tl).length() + (br - bl).length()) * 0.5;
                    let height = ((bl - tl).length() + (br - tr).length()) * 0.5;

                    // Create a quad for this cell
                    let mut quad = *base;
                    quad.position = [center.x - width * 0.5, center.y - height * 0.5];
                    quad.size = [width, height];

                    // Calculate skew from deformation
                    let skew_x = ((tr.y - tl.y) + (br.y - bl.y)) * 0.5 / width;
                    quad.transform_style[0] = skew_x.clamp(-0.5, 0.5);

                    output_buffer.push(quad);
                }
            }
        }

        EffectOutput::modified(output_buffer, true)
    }

    fn reset(&mut self) {
        self.mesh.reset();
        self.grabbed = None;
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
    fn wobbly_creation() {
        let effect = WobblyEffect::new(WobblyConfig::default());
        assert_eq!(effect.name(), "wobbly");
        assert_eq!(effect.id(), EffectId::Wobbly);
        assert!(!effect.is_active());
    }

    #[test]
    fn wobbly_responds_to_drag() {
        let effect = WobblyEffect::new(WobblyConfig::default());
        let kinds = effect.trigger_kinds();
        assert!(kinds.contains(&EffectTriggerKind::DragStart));
        assert!(kinds.contains(&EffectTriggerKind::DragMove));
        assert!(kinds.contains(&EffectTriggerKind::DragEnd));
    }

    #[test]
    fn drag_start_activates() {
        let mut effect = WobblyEffect::new(WobblyConfig::default());
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);

        effect.on_trigger(
            EffectTrigger::DragStart {
                position: Vec2::new(400.0, 300.0),
            },
            bounds,
        );

        assert!(effect.is_active());
        assert!(effect.grabbed.is_some());
    }

    #[test]
    fn drag_end_releases_grab() {
        let mut effect = WobblyEffect::new(WobblyConfig::default());
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);

        effect.on_trigger(
            EffectTrigger::DragStart {
                position: Vec2::new(400.0, 300.0),
            },
            bounds,
        );
        effect.on_trigger(
            EffectTrigger::DragEnd {
                position: Vec2::new(500.0, 300.0),
            },
            bounds,
        );

        assert!(effect.grabbed.is_none());
        // Still active until settled
        assert!(effect.is_active());
    }

    #[test]
    fn settles_after_release() {
        let mut effect = WobblyEffect::new(WobblyConfig {
            damping: 10.0, // High damping for fast settle
            ..Default::default()
        });
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);

        effect.on_trigger(
            EffectTrigger::DragStart {
                position: Vec2::new(400.0, 300.0),
            },
            bounds,
        );
        effect.on_trigger(
            EffectTrigger::DragEnd {
                position: Vec2::new(400.0, 300.0),
            },
            bounds,
        );

        // Run physics until settled
        for _ in 0..1000 {
            if !effect.update(1.0 / 60.0) {
                break;
            }
        }

        assert!(!effect.is_active());
    }
}
