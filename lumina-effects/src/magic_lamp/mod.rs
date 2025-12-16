//! Magic lamp minimize/restore effect.
//!
//! Classic genie-style animation where the window "pours" into the dock/taskbar.

mod curve;

use crate::mesh::MeshGrid;
use glam::Vec2;
use lumina::effects::{
    EffectId, EffectOutput, EffectTrigger, EffectTriggerKind, WindowEffect,
};
use lumina::{QuadInstance, Rect};

/// Magic lamp effect configuration.
#[derive(Debug, Clone)]
pub struct MagicLampConfig {
    /// Animation duration in seconds. Default: 0.4
    pub duration: f32,
    /// Delay between rows (wave effect). Default: 0.05
    pub wave_delay: f32,
    /// Final width ratio at target. Default: 0.1
    pub squeeze_factor: f32,
    /// Grid resolution. Default: 12
    pub grid_resolution: usize,
}

impl Default for MagicLampConfig {
    fn default() -> Self {
        Self {
            duration: 0.4,
            wave_delay: 0.05,
            squeeze_factor: 0.1,
            grid_resolution: 12,
        }
    }
}

/// Magic lamp minimize/restore effect.
pub struct MagicLampEffect {
    mesh: MeshGrid,
    config: MagicLampConfig,
    /// Animation progress (0.0 to 1.0)
    progress: f32,
    /// Source position (window center)
    source: Vec2,
    /// Target position (dock icon)
    target: Vec2,
    /// Whether minimizing (true) or restoring (false)
    minimizing: bool,
    /// Active state
    active: bool,
    /// Window bounds
    bounds: Rect,
}

impl MagicLampEffect {
    /// Create a new magic lamp effect.
    pub fn new(config: MagicLampConfig) -> Self {
        let bounds = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mesh = MeshGrid::new(bounds, config.grid_resolution);

        Self {
            mesh,
            config,
            progress: 0.0,
            source: Vec2::ZERO,
            target: Vec2::ZERO,
            minimizing: true,
            active: false,
            bounds,
        }
    }

    /// Get the animation progress (0.0-1.0).
    pub fn progress(&self) -> f32 {
        self.progress
    }

    /// Check if currently minimizing (vs restoring).
    pub fn is_minimizing(&self) -> bool {
        self.minimizing
    }

    fn update_mesh_to_curve(&mut self) {
        let (w, h) = self.mesh.resolution();
        let progress = if self.minimizing {
            self.progress
        } else {
            1.0 - self.progress
        };

        for y in 0..h {
            // Each row has a time offset (wave effect)
            let row_progress = (progress - y as f32 * self.config.wave_delay).clamp(0.0, 1.0);

            // Calculate width at this progress
            let width_factor = 1.0 - row_progress * (1.0 - self.config.squeeze_factor);

            // Calculate position along curve
            let curve_pos = curve::cubic_bezier(
                self.source,
                self.source + Vec2::new(0.0, (self.target.y - self.source.y) * 0.3),
                self.target + Vec2::new(0.0, (self.source.y - self.target.y) * 0.3),
                self.target,
                row_progress,
            );

            for x in 0..w {
                // Calculate horizontal position relative to center
                let rest = self.mesh.rest_position(x, y);
                let center_x = self.bounds.x + self.bounds.width * 0.5;
                let offset_x = rest.x - center_x;

                // Apply squeeze and position along curve
                let new_x = curve_pos.x + offset_x * width_factor;
                let new_y = curve_pos.y + (rest.y - self.source.y) * (1.0 - row_progress);

                self.mesh.set_vertex(x, y, Vec2::new(new_x, new_y));
            }
        }
    }
}

impl Default for MagicLampEffect {
    fn default() -> Self {
        Self::new(MagicLampConfig::default())
    }
}

impl WindowEffect for MagicLampEffect {
    fn name(&self) -> &'static str {
        "magic_lamp"
    }

    fn id(&self) -> EffectId {
        EffectId::MagicLamp
    }

    fn trigger_kinds(&self) -> &'static [EffectTriggerKind] {
        &[EffectTriggerKind::Minimize, EffectTriggerKind::Unminimize]
    }

    fn on_trigger(&mut self, trigger: EffectTrigger, bounds: Rect) {
        self.bounds = bounds;
        self.mesh = MeshGrid::new(bounds, self.config.grid_resolution);

        match trigger {
            EffectTrigger::Minimize { target } => {
                self.source = Vec2::new(
                    bounds.x + bounds.width * 0.5,
                    bounds.y + bounds.height * 0.5,
                );
                self.target = target;
                self.progress = 0.0;
                self.minimizing = true;
                self.active = true;
            }
            EffectTrigger::Unminimize { from } => {
                self.target = Vec2::new(
                    bounds.x + bounds.width * 0.5,
                    bounds.y + bounds.height * 0.5,
                );
                self.source = from;
                self.progress = 0.0;
                self.minimizing = false;
                self.active = true;
            }
            _ => {}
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

        self.update_mesh_to_curve();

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

        let (w, h) = self.mesh.resolution();

        for base in base_instances {
            for cy in 0..(h - 1) {
                for cx in 0..(w - 1) {
                    let tl = self.mesh.vertex(cx, cy);
                    let tr = self.mesh.vertex(cx + 1, cy);
                    let bl = self.mesh.vertex(cx, cy + 1);
                    let br = self.mesh.vertex(cx + 1, cy + 1);

                    let center = (tl + tr + bl + br) * 0.25;
                    let width = ((tr - tl).length() + (br - bl).length()) * 0.5;
                    let height = ((bl - tl).length() + (br - tr).length()) * 0.5;

                    if width < 0.5 || height < 0.5 {
                        continue; // Skip collapsed cells
                    }

                    let mut quad = *base;
                    quad.position = [center.x - width * 0.5, center.y - height * 0.5];
                    quad.size = [width, height];

                    output_buffer.push(quad);
                }
            }
        }

        EffectOutput::modified(output_buffer, true)
    }

    fn reset(&mut self) {
        self.mesh.reset();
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
    fn magic_lamp_creation() {
        let effect = MagicLampEffect::default();
        assert_eq!(effect.name(), "magic_lamp");
        assert!(!effect.is_active());
    }

    #[test]
    fn minimize_trigger() {
        let mut effect = MagicLampEffect::default();
        let bounds = Rect::new(100.0, 100.0, 800.0, 600.0);

        effect.on_trigger(
            EffectTrigger::Minimize {
                target: Vec2::new(50.0, 900.0),
            },
            bounds,
        );

        assert!(effect.is_active());
        assert!(effect.is_minimizing());
        assert_eq!(effect.progress(), 0.0);
    }

    #[test]
    fn animation_progresses() {
        let mut effect = MagicLampEffect::new(MagicLampConfig {
            duration: 1.0,
            ..Default::default()
        });
        let bounds = Rect::new(0.0, 0.0, 800.0, 600.0);

        effect.on_trigger(
            EffectTrigger::Minimize {
                target: Vec2::new(400.0, 900.0),
            },
            bounds,
        );

        effect.update(0.5);
        assert!((effect.progress() - 0.5).abs() < 0.01);

        effect.update(0.5);
        assert!((effect.progress() - 1.0).abs() < 0.01);
        assert!(!effect.is_active());
    }
}
