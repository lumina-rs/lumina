//! Quaternion math for 3D rotations.
//!
//! Provides utilities for converting between rotation representations
//! and interpolating between quaternions. All functions operate on
//! `[f32; 4]` arrays representing quaternions in `[x, y, z, w]` format.
//!
//! # Format
//!
//! Quaternions are stored as `[x, y, z, w]` where:
//! - `x`, `y`, `z` are the vector (imaginary) components
//! - `w` is the scalar (real) component
//!
//! The identity quaternion (no rotation) is `[0, 0, 0, 1]`.

/// The identity quaternion representing no rotation.
pub const IDENTITY: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

/// Converts an axis-angle rotation to a quaternion.
///
/// # Arguments
/// * `axis` - Unit vector axis of rotation [x, y, z]
/// * `degrees` - Rotation angle in degrees
///
/// # Returns
/// Quaternion as [x, y, z, w]
///
/// # Example
/// ```
/// use lumina::math::quaternion::axis_angle_to_quaternion;
///
/// // Rotate 90 degrees around Y axis
/// let q = axis_angle_to_quaternion([0.0, 1.0, 0.0], 90.0);
/// ```
pub fn axis_angle_to_quaternion(axis: [f32; 3], degrees: f32) -> [f32; 4] {
    let radians = degrees.to_radians();
    let half_angle = radians * 0.5;
    let sin_half = half_angle.sin();
    let cos_half = half_angle.cos();

    // Normalize axis
    let len_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
    if len_sq < 1e-10 {
        return IDENTITY;
    }
    let len = len_sq.sqrt();
    let nx = axis[0] / len;
    let ny = axis[1] / len;
    let nz = axis[2] / len;

    [nx * sin_half, ny * sin_half, nz * sin_half, cos_half]
}

/// Converts Euler angles to a quaternion.
///
/// Applies rotations in XYZ order (pitch, then yaw, then roll).
///
/// # Arguments
/// * `x` - Rotation around X axis in degrees (pitch)
/// * `y` - Rotation around Y axis in degrees (yaw)
/// * `z` - Rotation around Z axis in degrees (roll)
///
/// # Returns
/// Quaternion as [x, y, z, w]
///
/// # Example
/// ```
/// use lumina::math::quaternion::euler_to_quaternion;
///
/// // Tilt 30 degrees forward
/// let q = euler_to_quaternion(30.0, 0.0, 0.0);
/// ```
pub fn euler_to_quaternion(x_degrees: f32, y_degrees: f32, z_degrees: f32) -> [f32; 4] {
    let x = x_degrees.to_radians() * 0.5;
    let y = y_degrees.to_radians() * 0.5;
    let z = z_degrees.to_radians() * 0.5;

    let cx = x.cos();
    let sx = x.sin();
    let cy = y.cos();
    let sy = y.sin();
    let cz = z.cos();
    let sz = z.sin();

    // XYZ order: Rz * Ry * Rx
    [
        sx * cy * cz - cx * sy * sz,
        cx * sy * cz + sx * cy * sz,
        cx * cy * sz - sx * sy * cz,
        cx * cy * cz + sx * sy * sz,
    ]
}

/// Spherical linear interpolation between two quaternions.
///
/// Produces smooth rotation interpolation along the shortest path.
///
/// # Arguments
/// * `a` - Start quaternion [x, y, z, w]
/// * `b` - End quaternion [x, y, z, w]
/// * `t` - Interpolation factor (0.0 = a, 1.0 = b)
///
/// # Returns
/// Interpolated quaternion as [x, y, z, w]
///
/// # Example
/// ```
/// use lumina::math::quaternion::{slerp, IDENTITY, axis_angle_to_quaternion};
///
/// let start = IDENTITY;
/// let end = axis_angle_to_quaternion([0.0, 1.0, 0.0], 90.0);
/// let mid = slerp(start, end, 0.5); // 45 degrees around Y
/// ```
pub fn slerp(a: [f32; 4], b: [f32; 4], t: f32) -> [f32; 4] {
    // Compute dot product (cosine of angle)
    let mut dot = a[0] * b[0] + a[1] * b[1] + a[2] * b[2] + a[3] * b[3];

    // If dot is negative, negate one quaternion to take shorter path
    let mut b = b;
    if dot < 0.0 {
        b = [-b[0], -b[1], -b[2], -b[3]];
        dot = -dot;
    }

    // If quaternions are very close, use linear interpolation
    if dot > 0.9995 {
        return normalize([
            a[0] + t * (b[0] - a[0]),
            a[1] + t * (b[1] - a[1]),
            a[2] + t * (b[2] - a[2]),
            a[3] + t * (b[3] - a[3]),
        ]);
    }

    // Clamp dot to valid range for acos
    let dot = dot.clamp(-1.0, 1.0);
    let theta = dot.acos();
    let sin_theta = theta.sin();

    let s0 = ((1.0 - t) * theta).sin() / sin_theta;
    let s1 = (t * theta).sin() / sin_theta;

    [
        s0 * a[0] + s1 * b[0],
        s0 * a[1] + s1 * b[1],
        s0 * a[2] + s1 * b[2],
        s0 * a[3] + s1 * b[3],
    ]
}

/// Normalizes a quaternion to unit length.
///
/// # Arguments
/// * `q` - Quaternion [x, y, z, w]
///
/// # Returns
/// Unit quaternion
pub fn normalize(q: [f32; 4]) -> [f32; 4] {
    let len_sq = q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3];
    if len_sq < 1e-10 {
        return IDENTITY;
    }
    let len = len_sq.sqrt();
    [q[0] / len, q[1] / len, q[2] / len, q[3] / len]
}

/// Multiplies two quaternions (combines rotations).
///
/// The result represents first applying `a`, then `b`.
///
/// # Arguments
/// * `a` - First rotation
/// * `b` - Second rotation
///
/// # Returns
/// Combined rotation as quaternion
pub fn multiply(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}

/// Converts a quaternion to a 3x3 rotation matrix (column-major).
///
/// Useful for GPU shader consumption.
///
/// # Arguments
/// * `q` - Unit quaternion [x, y, z, w]
///
/// # Returns
/// 3x3 rotation matrix as 9 floats in column-major order
pub fn to_mat3(q: [f32; 4]) -> [f32; 9] {
    let x = q[0];
    let y = q[1];
    let z = q[2];
    let w = q[3];

    let x2 = x + x;
    let y2 = y + y;
    let z2 = z + z;

    let xx = x * x2;
    let xy = x * y2;
    let xz = x * z2;
    let yy = y * y2;
    let yz = y * z2;
    let zz = z * z2;
    let wx = w * x2;
    let wy = w * y2;
    let wz = w * z2;

    // Column-major order
    [
        1.0 - (yy + zz),
        xy + wz,
        xz - wy,
        xy - wz,
        1.0 - (xx + zz),
        yz + wx,
        xz + wy,
        yz - wx,
        1.0 - (xx + yy),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f32::consts::FRAC_1_SQRT_2;

    fn approx_eq(a: [f32; 4], b: [f32; 4], epsilon: f32) -> bool {
        (a[0] - b[0]).abs() < epsilon
            && (a[1] - b[1]).abs() < epsilon
            && (a[2] - b[2]).abs() < epsilon
            && (a[3] - b[3]).abs() < epsilon
    }

    #[test]
    fn test_identity() {
        assert_eq!(IDENTITY, [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn test_axis_angle_zero() {
        let q = axis_angle_to_quaternion([0.0, 1.0, 0.0], 0.0);
        assert!(approx_eq(q, IDENTITY, 1e-6));
    }

    #[test]
    fn test_axis_angle_90_y() {
        let q = axis_angle_to_quaternion([0.0, 1.0, 0.0], 90.0);
        let expected = [0.0, FRAC_1_SQRT_2, 0.0, FRAC_1_SQRT_2];
        assert!(approx_eq(q, expected, 1e-5));
    }

    #[test]
    fn test_euler_identity() {
        let q = euler_to_quaternion(0.0, 0.0, 0.0);
        assert!(approx_eq(q, IDENTITY, 1e-6));
    }

    #[test]
    fn test_euler_y_90() {
        let q = euler_to_quaternion(0.0, 90.0, 0.0);
        let expected = axis_angle_to_quaternion([0.0, 1.0, 0.0], 90.0);
        assert!(approx_eq(q, expected, 1e-5));
    }

    #[test]
    fn test_slerp_endpoints() {
        let a = IDENTITY;
        let b = axis_angle_to_quaternion([0.0, 1.0, 0.0], 90.0);

        let t0 = slerp(a, b, 0.0);
        let t1 = slerp(a, b, 1.0);

        assert!(approx_eq(t0, a, 1e-5));
        assert!(approx_eq(t1, b, 1e-5));
    }

    #[test]
    fn test_slerp_midpoint() {
        let a = IDENTITY;
        let b = axis_angle_to_quaternion([0.0, 1.0, 0.0], 90.0);
        let mid = slerp(a, b, 0.5);
        let expected = axis_angle_to_quaternion([0.0, 1.0, 0.0], 45.0);
        assert!(approx_eq(mid, expected, 1e-5));
    }

    #[test]
    fn test_normalize() {
        let q = [1.0, 2.0, 3.0, 4.0];
        let n = normalize(q);
        let len_sq = n[0] * n[0] + n[1] * n[1] + n[2] * n[2] + n[3] * n[3];
        assert!((len_sq - 1.0).abs() < 1e-6);
    }

    #[test]
    fn test_multiply_identity() {
        let q = axis_angle_to_quaternion([1.0, 0.0, 0.0], 45.0);
        let result = multiply(q, IDENTITY);
        assert!(approx_eq(result, q, 1e-6));
    }

    #[test]
    fn test_to_mat3_identity() {
        let mat = to_mat3(IDENTITY);
        // Identity rotation matrix
        let expected = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
        for i in 0..9 {
            assert!(
                (mat[i] - expected[i]).abs() < 1e-6,
                "mat[{i}] = {}, expected {}",
                mat[i],
                expected[i]
            );
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod proptests {
    use super::*;
    use proptest::prelude::*;

    fn quat_len_sq(q: [f32; 4]) -> f32 {
        q[0] * q[0] + q[1] * q[1] + q[2] * q[2] + q[3] * q[3]
    }

    /// Two quaternions are approximately equal (accounting for sign ambiguity: q == -q).
    fn quat_approx_eq(a: [f32; 4], b: [f32; 4], eps: f32) -> bool {
        let same = (0..4).all(|i| (a[i] - b[i]).abs() < eps);
        let neg = (0..4).all(|i| (a[i] + b[i]).abs() < eps);
        same || neg
    }

    fn any_f32() -> impl Strategy<Value = f32> {
        -1e3f32..1e3f32
    }

    fn any_quat_raw() -> impl Strategy<Value = [f32; 4]> {
        [any_f32(), any_f32(), any_f32(), any_f32()]
    }

    fn any_axis_raw() -> impl Strategy<Value = [f32; 3]> {
        [any_f32(), any_f32(), any_f32()]
    }

    proptest! {
        #[test]
        fn axis_angle_produces_normalized(
            axis in any_axis_raw(),
            degrees in -720.0f32..720.0f32,
        ) {
            let q = axis_angle_to_quaternion(axis, degrees);
            let len_sq = quat_len_sq(q);
            prop_assert!((len_sq - 1.0).abs() < 1e-5,
                "axis_angle_to_quaternion not normalized: len_sq={}", len_sq);
        }

        #[test]
        fn euler_produces_normalized(
            x in -720.0f32..720.0f32,
            y in -720.0f32..720.0f32,
            z in -720.0f32..720.0f32,
        ) {
            let q = euler_to_quaternion(x, y, z);
            let len_sq = quat_len_sq(q);
            prop_assert!((len_sq - 1.0).abs() < 1e-5,
                "euler_to_quaternion not normalized: len_sq={}", len_sq);
        }

        #[test]
        fn slerp_at_zero_returns_start(
            a_raw in any_quat_raw(),
            b_raw in any_quat_raw(),
        ) {
            let a = normalize(a_raw);
            let b = normalize(b_raw);
            let result = slerp(a, b, 0.0);
            prop_assert!(quat_approx_eq(result, a, 1e-4),
                "slerp(a, b, 0) != a: result={:?}, a={:?}", result, a);
        }

        #[test]
        fn slerp_at_one_returns_end(
            a_raw in any_quat_raw(),
            b_raw in any_quat_raw(),
        ) {
            let a = normalize(a_raw);
            let b = normalize(b_raw);
            let result = slerp(a, b, 1.0);
            prop_assert!(quat_approx_eq(result, b, 1e-4),
                "slerp(a, b, 1) != b: result={:?}, b={:?}", result, b);
        }

        #[test]
        fn slerp_produces_normalized(
            a_raw in any_quat_raw(),
            b_raw in any_quat_raw(),
            t in 0.0f32..=1.0f32,
        ) {
            let a = normalize(a_raw);
            let b = normalize(b_raw);
            let result = slerp(a, b, t);
            let len_sq = quat_len_sq(result);
            prop_assert!((len_sq - 1.0).abs() < 1e-4,
                "slerp output not normalized: len_sq={}, t={}", len_sq, t);
        }

        #[test]
        fn multiply_with_identity(q_raw in any_quat_raw()) {
            let q = normalize(q_raw);
            let right = multiply(q, IDENTITY);
            let left = multiply(IDENTITY, q);
            prop_assert!(quat_approx_eq(right, q, 1e-5),
                "q * identity != q: result={:?}, q={:?}", right, q);
            prop_assert!(quat_approx_eq(left, q, 1e-5),
                "identity * q != q: result={:?}, q={:?}", left, q);
        }

        #[test]
        fn normalize_is_idempotent(q_raw in any_quat_raw()) {
            let n1 = normalize(q_raw);
            let n2 = normalize(n1);
            prop_assert!(quat_approx_eq(n1, n2, 1e-6),
                "normalize not idempotent: n1={:?}, n2={:?}", n1, n2);
        }

        #[test]
        fn to_mat3_produces_orthogonal_matrix(q_raw in any_quat_raw()) {
            let q = normalize(q_raw);
            let m = to_mat3(q);

            // Extract columns (matrix is column-major)
            let c0 = [m[0], m[1], m[2]];
            let c1 = [m[3], m[4], m[5]];
            let c2 = [m[6], m[7], m[8]];

            let dot = |a: [f32; 3], b: [f32; 3]| -> f32 {
                a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
            };
            let col_len = |c: [f32; 3]| -> f32 { dot(c, c).sqrt() };

            // Each column should have unit length
            prop_assert!((col_len(c0) - 1.0).abs() < 1e-4,
                "column 0 length: {}", col_len(c0));
            prop_assert!((col_len(c1) - 1.0).abs() < 1e-4,
                "column 1 length: {}", col_len(c1));
            prop_assert!((col_len(c2) - 1.0).abs() < 1e-4,
                "column 2 length: {}", col_len(c2));

            // Distinct columns should be orthogonal
            prop_assert!(dot(c0, c1).abs() < 1e-4,
                "c0·c1 = {}", dot(c0, c1));
            prop_assert!(dot(c0, c2).abs() < 1e-4,
                "c0·c2 = {}", dot(c0, c2));
            prop_assert!(dot(c1, c2).abs() < 1e-4,
                "c1·c2 = {}", dot(c1, c2));
        }
    }
}
