//! Reference implementations of SDF functions for testing.
//!
//! These are Rust ports of the WGSL functions in `src/backend/shaders/sdf.wgsl`.
//! They serve two roles:
//!
//! 1. **Property tests** — unit tests here verify mathematical invariants
//!    (boundary = 0, inside < 0, outside > 0, continuity) that golden image
//!    tests cannot catch (since goldens lock in whatever the shader produces).
//!
//! 2. **GPU conformance baseline** — the compute test in `tests/visual/sdf_compute.rs`
//!    evaluates the *real* WGSL shader on the GPU and compares against these
//!    reference implementations. This catches drift if someone edits the WGSL
//!    without updating this file (or vice versa).

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, PI, TAU};

/// Signed distance to an annular sector (thick arc).
///
/// Mirror of `sd_arc` in `sdf.wgsl`. Parameters:
/// - `p`: point relative to element center (screen coords: x right, y down)
/// - `start_angle`: start angle in radians, clockwise from top (12 o'clock)
/// - `sweep_angle`: sweep in radians (0 to TAU)
/// - `inner_r`: inner radius in pixels
/// - `outer_r`: outer radius in pixels
pub fn sd_arc(p: [f32; 2], start_angle: f32, sweep_angle: f32, inner_r: f32, outer_r: f32) -> f32 {
    // Full circle: annular ring distance
    if sweep_angle >= TAU - 0.001 {
        let dist = (p[0] * p[0] + p[1] * p[1]).sqrt();
        let mid_r = (inner_r + outer_r) * 0.5;
        let half_t = (outer_r - inner_r) * 0.5;
        return (dist - mid_r).abs() - half_t;
    }

    let mid_angle = start_angle + sweep_angle * 0.5;
    let half_sweep = sweep_angle * 0.5;

    // Rotate so arc center aligns with -Y
    let ca = mid_angle.cos();
    let sa = mid_angle.sin();
    let qx = (p[0] * ca + p[1] * sa).abs(); // includes mirror
    let qy = -p[0] * sa + p[1] * ca;

    let sc = half_sweep.sin();
    let cc = half_sweep.cos();
    let arc_dir = [sc, -cc];

    let dist_from_center = (qx * qx + qy * qy).sqrt();
    let mid_r = (inner_r + outer_r) * 0.5;
    let half_t = (outer_r - inner_r) * 0.5;

    // Angular boundary test (IQ's arc SDF adapted to -Y center)
    let cross_val = qx * cc + qy * sc;

    if cross_val <= 0.0 {
        // Inside angular span: intersection of annular ring + angular wedge
        let radial_dist = (dist_from_center - mid_r).abs() - half_t;
        radial_dist.max(cross_val)
    } else {
        // Outside angular span: distance to cap line segment
        let p_outer = [arc_dir[0] * outer_r, arc_dir[1] * outer_r];
        let p_inner = [arc_dir[0] * inner_r, arc_dir[1] * inner_r];
        let cap_dx = p_outer[0] - p_inner[0];
        let cap_dy = p_outer[1] - p_inner[1];
        let cap_len_sq = cap_dx * cap_dx + cap_dy * cap_dy;

        if cap_len_sq > 0.001 {
            let diff = [qx - p_inner[0], qy - p_inner[1]];
            let t = ((diff[0] * cap_dx + diff[1] * cap_dy) / cap_len_sq).clamp(0.0, 1.0);
            let closest = [p_inner[0] + cap_dx * t, p_inner[1] + cap_dy * t];
            let dx = qx - closest[0];
            let dy = qy - closest[1];
            (dx * dx + dy * dy).sqrt()
        } else {
            1e10
        }
    }
}

/// Helper: direction vector for a clockwise-from-top angle.
fn cw_dir(angle: f32) -> [f32; 2] {
    [angle.sin(), -angle.cos()]
}

/// Helper: point at given radius along a clockwise-from-top angle.
fn point_on_arc(angle: f32, radius: f32) -> [f32; 2] {
    let d = cw_dir(angle);
    [d[0] * radius, d[1] * radius]
}

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f32 = 0.01;

    fn assert_approx(actual: f32, expected: f32, tolerance: f32, msg: &str) {
        assert!(
            (actual - expected).abs() <= tolerance,
            "{msg}: expected {expected:.4}, got {actual:.4} (tol {tolerance})"
        );
    }

    fn assert_inside(val: f32, msg: &str) {
        assert!(val < -EPS, "{msg}: expected inside (< 0), got {val:.4}");
    }

    fn assert_outside(val: f32, msg: &str) {
        assert!(val > EPS, "{msg}: expected outside (> 0), got {val:.4}");
    }

    fn assert_boundary(val: f32, msg: &str) {
        assert_approx(val, 0.0, 1.0, msg);
    }

    // ====================================================================
    // 1. Boundary points return SDF ≈ 0
    // ====================================================================

    #[test]
    fn arc_boundary_at_outer_radius() {
        // 90° arc starting at top, outer edge midway through sweep
        let d = sd_arc(point_on_arc(FRAC_PI_4, 50.0), 0.0, FRAC_PI_2, 0.0, 50.0);
        assert_boundary(d, "outer radius at mid-sweep");
    }

    #[test]
    fn arc_boundary_at_inner_radius() {
        // Ring: inner edge midway through sweep
        let d = sd_arc(point_on_arc(FRAC_PI_4, 37.5), 0.0, FRAC_PI_2, 37.5, 50.0);
        assert_boundary(d, "inner radius at mid-sweep");
    }

    #[test]
    fn arc_boundary_at_cap_endpoint() {
        // Point on the cap at start_angle, at mid_r
        let mid_r = (0.0 + 50.0) / 2.0;
        let d = sd_arc(point_on_arc(0.0, mid_r), 0.0, FRAC_PI_2, 0.0, 50.0);
        assert_boundary(d, "cap at start_angle");
    }

    #[test]
    fn arc_boundary_at_cap_end() {
        // Point on the cap at start_angle + sweep, at mid_r
        let mid_r = 25.0;
        let d = sd_arc(point_on_arc(FRAC_PI_2, mid_r), 0.0, FRAC_PI_2, 0.0, 50.0);
        assert_boundary(d, "cap at end_angle");
    }

    // ====================================================================
    // 2. Interior points return SDF < 0
    // ====================================================================

    #[test]
    fn arc_inside_center_of_pie() {
        // Center of a quarter pie (mid-sweep, mid-radius)
        let d = sd_arc(point_on_arc(FRAC_PI_4, 25.0), 0.0, FRAC_PI_2, 0.0, 50.0);
        assert_inside(d, "center of quarter pie");
    }

    #[test]
    fn arc_inside_ring() {
        // Center of a 270° ring (mid-sweep, mid-radius)
        let mid_r = (37.5 + 50.0) / 2.0;
        let d = sd_arc(
            point_on_arc(FRAC_PI_2, mid_r),
            0.0,
            3.0 * FRAC_PI_2,
            37.5,
            50.0,
        );
        assert_inside(d, "inside 270° ring");
    }

    #[test]
    fn arc_inside_wide_arc() {
        // A 270° arc: test point at 100° from start (well within sweep)
        let angle = 100.0_f32.to_radians();
        let d = sd_arc(point_on_arc(angle, 40.0), 0.0, 270.0_f32.to_radians(), 30.0, 50.0);
        assert_inside(d, "inside 270° arc at 100°");
    }

    // ====================================================================
    // 3. Exterior points return SDF > 0
    // ====================================================================

    #[test]
    fn arc_outside_past_sweep() {
        // Point past the end of a 90° arc (at 135°)
        let d = sd_arc(point_on_arc(135.0_f32.to_radians(), 25.0), 0.0, FRAC_PI_2, 0.0, 50.0);
        assert_outside(d, "past sweep end");
    }

    #[test]
    fn arc_outside_before_start() {
        // Point before the start of a 90° arc (at 315° = -45°)
        let d = sd_arc(
            point_on_arc(315.0_f32.to_radians(), 25.0),
            0.0,
            FRAC_PI_2,
            0.0,
            50.0,
        );
        assert_outside(d, "before sweep start");
    }

    #[test]
    fn arc_outside_beyond_outer_radius() {
        // Mid-sweep but far beyond outer radius
        let d = sd_arc(point_on_arc(FRAC_PI_4, 80.0), 0.0, FRAC_PI_2, 0.0, 50.0);
        assert_outside(d, "beyond outer radius");
    }

    #[test]
    fn arc_outside_inside_hole() {
        // Inside the hole of a ring
        let d = sd_arc(point_on_arc(FRAC_PI_4, 10.0), 0.0, FRAC_PI_2, 37.5, 50.0);
        assert_outside(d, "inside ring hole");
    }

    #[test]
    fn arc_outside_origin() {
        // Origin should be outside a ring
        let d = sd_arc([0.0, 0.0], 0.0, FRAC_PI_2, 37.5, 50.0);
        assert_outside(d, "origin outside ring");
    }

    // ====================================================================
    // 4. Angular boundary correctness for various sweep sizes
    //    This is the class of bug the sign error caused.
    // ====================================================================

    /// For any sweep angle, a point JUST inside the sweep boundary should be
    /// inside, and a point JUST outside should be outside.
    fn check_angular_boundary(sweep_deg: f32, inner_r: f32, outer_r: f32) {
        let sweep = sweep_deg.to_radians();
        let mid_r = (inner_r + outer_r) / 2.0;
        let start = 0.0_f32;

        // Point 2° inside the end boundary
        let inside_angle = start + sweep - 2.0_f32.to_radians();
        let d_in = sd_arc(point_on_arc(inside_angle, mid_r), start, sweep, inner_r, outer_r);
        assert!(
            d_in < 0.0,
            "sweep={sweep_deg}°: 2° inside end boundary should be negative, got {d_in:.4}"
        );

        // Point 5° outside the end boundary
        let outside_angle = start + sweep + 5.0_f32.to_radians();
        let d_out = sd_arc(point_on_arc(outside_angle, mid_r), start, sweep, inner_r, outer_r);
        assert!(
            d_out > 0.0,
            "sweep={sweep_deg}°: 5° past end boundary should be positive, got {d_out:.4}"
        );

        // Point 2° inside the start boundary
        let inside_start = start + 2.0_f32.to_radians();
        let d_in_s = sd_arc(point_on_arc(inside_start, mid_r), start, sweep, inner_r, outer_r);
        assert!(
            d_in_s < 0.0,
            "sweep={sweep_deg}°: 2° inside start boundary should be negative, got {d_in_s:.4}"
        );

        // Point 5° before the start boundary
        let before_start = start - 5.0_f32.to_radians();
        let d_out_s = sd_arc(point_on_arc(before_start, mid_r), start, sweep, inner_r, outer_r);
        assert!(
            d_out_s > 0.0,
            "sweep={sweep_deg}°: 5° before start boundary should be positive, got {d_out_s:.4}"
        );
    }

    #[test]
    fn angular_boundary_30_deg_pie() {
        check_angular_boundary(30.0, 0.0, 50.0);
    }

    #[test]
    fn angular_boundary_90_deg_pie() {
        check_angular_boundary(90.0, 0.0, 50.0);
    }

    #[test]
    fn angular_boundary_180_deg_ring() {
        check_angular_boundary(180.0, 30.0, 50.0);
    }

    #[test]
    fn angular_boundary_270_deg_ring() {
        check_angular_boundary(270.0, 37.5, 50.0);
    }

    #[test]
    fn angular_boundary_350_deg_ring() {
        check_angular_boundary(350.0, 35.0, 50.0);
    }

    // ====================================================================
    // 5. SDF continuity at angular boundary (no jumps)
    //    Walk across the cap edge and check the SDF doesn't jump.
    // ====================================================================

    #[test]
    fn sdf_continuous_across_cap() {
        let sweep = 270.0_f32.to_radians();
        let start = 0.0_f32;
        let inner_r = 37.5;
        let outer_r = 50.0;
        let mid_r = (inner_r + outer_r) / 2.0;

        // Walk from 2° inside to 2° outside the end boundary
        let boundary_angle = start + sweep;
        let steps = 100;
        let range = 4.0_f32.to_radians(); // ±2° around boundary
        let mut prev = None;

        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let angle = boundary_angle - range / 2.0 + range * t;
            let p = point_on_arc(angle, mid_r);
            let d = sd_arc(p, start, sweep, inner_r, outer_r);

            if let Some(prev_d) = prev {
                let jump: f32 = d - prev_d;
                assert!(
                    jump.abs() < 2.0,
                    "SDF discontinuity at step {i}: prev={prev_d:.4}, curr={d:.4}, jump={jump:.4}"
                );
            }
            prev = Some(d);
        }
    }

    #[test]
    fn sdf_continuous_across_cap_small_sweep() {
        let sweep = 30.0_f32.to_radians();
        let start = 0.0_f32;
        let outer_r = 50.0;
        let mid_r = 25.0;

        let boundary_angle = start + sweep;
        let steps = 100;
        let range = 4.0_f32.to_radians();
        let mut prev = None;

        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let angle = boundary_angle - range / 2.0 + range * t;
            let p = point_on_arc(angle, mid_r);
            let d = sd_arc(p, start, sweep, 0.0, outer_r);

            if let Some(prev_d) = prev {
                let jump: f32 = d - prev_d;
                assert!(
                    jump.abs() < 2.0,
                    "SDF discontinuity at step {i}: prev={prev_d:.4}, curr={d:.4}, jump={jump:.4}"
                );
            }
            prev = Some(d);
        }
    }

    // ====================================================================
    // 6. Full circle special case
    // ====================================================================

    #[test]
    fn full_circle_ring() {
        let d_center = sd_arc([0.0, 0.0], 0.0, TAU, 37.5, 50.0);
        assert_outside(d_center, "center of full ring");

        let d_mid = sd_arc([0.0, -43.75], 0.0, TAU, 37.5, 50.0);
        assert_inside(d_mid, "on midline of full ring");

        let d_outer = sd_arc([0.0, -50.0], 0.0, TAU, 37.5, 50.0);
        assert_boundary(d_outer, "outer edge of full ring");
    }

    // ====================================================================
    // 7. Non-zero start angles
    // ====================================================================

    #[test]
    fn arc_with_offset_start() {
        // 90° arc starting at 90° (right), sweeping to 180° (bottom)
        let mid_r = 25.0;
        // Point at 135° (mid-sweep) at mid_r — should be inside
        let d_in = sd_arc(point_on_arc(135.0_f32.to_radians(), mid_r), FRAC_PI_2, FRAC_PI_2, 0.0, 50.0);
        assert_inside(d_in, "inside offset arc");

        // Point at 45° (before start) — should be outside
        let d_out = sd_arc(point_on_arc(45.0_f32.to_radians(), mid_r), FRAC_PI_2, FRAC_PI_2, 0.0, 50.0);
        assert_outside(d_out, "before offset arc start");
    }

    #[test]
    fn arc_with_negative_start() {
        // Arc from -45° to +45° (centered on top)
        let mid_r = 25.0;
        let d_in = sd_arc(point_on_arc(0.0, mid_r), -FRAC_PI_4, FRAC_PI_2, 0.0, 50.0);
        assert_inside(d_in, "inside negative-start arc at 0°");

        let d_out = sd_arc(point_on_arc(PI, mid_r), -FRAC_PI_4, FRAC_PI_2, 0.0, 50.0);
        assert_outside(d_out, "bottom of negative-start arc");
    }

    // ====================================================================
    // 8. Symmetry: SDF should be symmetric about the arc's center axis
    // ====================================================================

    #[test]
    fn arc_symmetric_about_center() {
        let sweep = FRAC_PI_2;
        let start = 0.0_f32;
        let mid_angle = start + sweep / 2.0;
        let mid_r = 25.0;

        // Two points equidistant from center axis, inside the sweep
        let offset = 10.0_f32.to_radians();
        let p1 = point_on_arc(mid_angle + offset, mid_r);
        let p2 = point_on_arc(mid_angle - offset, mid_r);

        let d1 = sd_arc(p1, start, sweep, 0.0, 50.0);
        let d2 = sd_arc(p2, start, sweep, 0.0, 50.0);

        assert_approx(d1, d2, 0.01, "symmetric points should have equal SDF");
    }
}
