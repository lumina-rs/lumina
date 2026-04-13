//! Helpers for projecting 3D positions to 2D screen space.
//!
//! These utilities are designed for game UI integration, allowing UI elements
//! to be positioned relative to 3D world objects (e.g., health bars above enemies,
//! nameplates, damage numbers).

use glam::{Mat4, Vec2, Vec3, Vec4};

/// Project a 3D world position to 2D screen coordinates.
///
/// Returns `None` if the point is behind the camera or outside the view frustum.
///
/// # Arguments
///
/// * `world_pos` - The 3D position in world space
/// * `view_matrix` - The camera's view matrix (world → view space)
/// * `projection_matrix` - The camera's projection matrix (view → clip space)
/// * `viewport_size` - The size of the viewport in pixels
///
/// # Example
///
/// ```rust
/// use glam::{Mat4, Vec2, Vec3};
/// use lumina::math::projection::world_to_screen;
/// use std::f32::consts::FRAC_PI_4;
///
/// let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
/// let proj = Mat4::perspective_rh(FRAC_PI_4, 16.0 / 9.0, 0.1, 100.0);
///
/// let screen_pos = world_to_screen(
///     Vec3::ZERO,
///     view,
///     proj,
///     Vec2::new(1920.0, 1080.0),
/// );
///
/// if let Some(pos) = screen_pos {
///     // Draw health bar at pos
///     println!("Screen position: {:?}", pos);
/// }
/// ```
pub fn world_to_screen(
    world_pos: Vec3,
    view_matrix: Mat4,
    projection_matrix: Mat4,
    viewport_size: Vec2,
) -> Option<Vec2> {
    let clip_pos =
        projection_matrix * view_matrix * Vec4::new(world_pos.x, world_pos.y, world_pos.z, 1.0);

    // Behind camera
    if clip_pos.w <= 0.0 {
        return None;
    }

    // Perspective divide
    let ndc = Vec3::new(
        clip_pos.x / clip_pos.w,
        clip_pos.y / clip_pos.w,
        clip_pos.z / clip_pos.w,
    );

    // Outside clip volume
    if ndc.x < -1.0 || ndc.x > 1.0 || ndc.y < -1.0 || ndc.y > 1.0 {
        return None;
    }

    // Convert to screen coordinates (flip Y for screen space)
    Some(Vec2::new(
        (ndc.x + 1.0) * 0.5 * viewport_size.x,
        (1.0 - ndc.y) * 0.5 * viewport_size.y,
    ))
}

/// Calculate UI scale based on distance from camera.
///
/// Useful for world-space UI that should appear smaller when far away,
/// providing depth cues while maintaining readability.
///
/// # Arguments
///
/// * `world_pos` - The 3D position in world space
/// * `camera_pos` - The camera's position in world space
/// * `base_scale` - The scale at unit distance (1.0 unit away)
/// * `min_scale` - Minimum scale (prevents UI from becoming too small)
/// * `max_scale` - Maximum scale (prevents UI from becoming too large)
///
/// # Example
///
/// ```rust
/// use glam::Vec3;
/// use lumina::math::projection::distance_scale;
///
/// let enemy_pos = Vec3::new(10.0, 0.0, 0.0);
/// let camera_pos = Vec3::ZERO;
///
/// // Health bar scale based on distance
/// let scale = distance_scale(enemy_pos, camera_pos, 10.0, 0.5, 3.0);
/// println!("Scale at distance {}: {}", (enemy_pos - camera_pos).length(), scale);
/// ```
pub fn distance_scale(
    world_pos: Vec3,
    camera_pos: Vec3,
    base_scale: f32,
    min_scale: f32,
    max_scale: f32,
) -> f32 {
    let distance = (world_pos - camera_pos).length();
    let scale = base_scale / distance.max(0.1);
    scale.clamp(min_scale, max_scale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_PI_4;

    #[test]
    fn world_to_screen_center_of_viewport() {
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        let proj = Mat4::perspective_rh(FRAC_PI_4, 16.0 / 9.0, 0.1, 100.0);

        let result = world_to_screen(Vec3::ZERO, view, proj, Vec2::new(1920.0, 1080.0));

        assert!(result.is_some());
        let pos = result.unwrap();
        // Center of screen should be roughly at the middle
        assert!(
            (pos.x - 960.0).abs() < 1.0,
            "x was {}, expected ~960",
            pos.x
        );
        assert!(
            (pos.y - 540.0).abs() < 1.0,
            "y was {}, expected ~540",
            pos.y
        );
    }

    #[test]
    fn world_to_screen_behind_camera_returns_none() {
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        let proj = Mat4::perspective_rh(FRAC_PI_4, 16.0 / 9.0, 0.1, 100.0);

        // Point behind the camera (z > 10 in world space means behind camera at z=10 looking at origin)
        let result = world_to_screen(
            Vec3::new(0.0, 0.0, 20.0),
            view,
            proj,
            Vec2::new(1920.0, 1080.0),
        );
        assert!(result.is_none());
    }

    #[test]
    fn world_to_screen_outside_frustum_returns_none() {
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        let proj = Mat4::perspective_rh(FRAC_PI_4, 16.0 / 9.0, 0.1, 100.0);

        // Point way off to the side
        let result = world_to_screen(
            Vec3::new(100.0, 0.0, 0.0),
            view,
            proj,
            Vec2::new(1920.0, 1080.0),
        );
        assert!(result.is_none());
    }

    #[test]
    fn world_to_screen_point_in_view() {
        let view = Mat4::look_at_rh(Vec3::new(0.0, 0.0, 10.0), Vec3::ZERO, Vec3::Y);
        let proj = Mat4::perspective_rh(FRAC_PI_4, 16.0 / 9.0, 0.1, 100.0);

        // Point slightly to the right of center (should be in right half of screen)
        let result = world_to_screen(
            Vec3::new(1.0, 0.0, 0.0),
            view,
            proj,
            Vec2::new(1920.0, 1080.0),
        );
        assert!(result.is_some());
        let pos = result.unwrap();
        assert!(pos.x > 960.0, "x was {}, expected > 960", pos.x);
    }

    #[test]
    fn distance_scale_decreases_with_distance() {
        let camera = Vec3::ZERO;
        let near = distance_scale(Vec3::new(0.0, 0.0, 5.0), camera, 1.0, 0.1, 10.0);
        let far = distance_scale(Vec3::new(0.0, 0.0, 20.0), camera, 1.0, 0.1, 10.0);
        assert!(
            near > far,
            "near scale {} should be > far scale {}",
            near,
            far
        );
    }

    #[test]
    fn distance_scale_clamps_to_max() {
        let camera = Vec3::ZERO;
        // Very close - should clamp to max
        let very_close = distance_scale(Vec3::new(0.0, 0.0, 0.01), camera, 1.0, 0.5, 2.0);
        assert!(very_close <= 2.0, "scale {} should be <= 2.0", very_close);
    }

    #[test]
    fn distance_scale_clamps_to_min() {
        let camera = Vec3::ZERO;
        // Very far - should clamp to min
        let very_far = distance_scale(Vec3::new(0.0, 0.0, 1000.0), camera, 1.0, 0.5, 2.0);
        assert!(very_far >= 0.5, "scale {} should be >= 0.5", very_far);
    }

    #[test]
    fn distance_scale_handles_zero_distance() {
        let camera = Vec3::ZERO;
        // Same position - distance is 0, but we clamp to 0.1 minimum
        let scale = distance_scale(Vec3::ZERO, camera, 1.0, 0.5, 2.0);
        // Should return max_scale since base_scale / 0.1 = 10.0 which is clamped to 2.0
        assert_eq!(scale, 2.0);
    }
}
