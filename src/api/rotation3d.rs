//! 3D rotation representation for UI elements.
//!
//! Provides multiple ways to specify 3D rotations with automatic conversion
//! to quaternions for GPU transmission.

use crate::math::quaternion;

/// 3D rotation representation.
///
/// Provides multiple ways to specify rotation for different use cases.
/// All variants convert to quaternion `[x, y, z, w]` for GPU transmission.
///
/// # Variants
///
/// - `None` - No rotation (identity)
/// - `AxisAngle` - Rotate around an axis by an angle (matches SwiftUI's rotation3DEffect)
/// - `Euler` - XYZ Euler angles (intuitive for simple rotations)
/// - `Quaternion` - Direct quaternion for animation interpolation
///
/// # Example
///
/// ```
/// use lumina::Rotation3D;
///
/// // Card flip animation around Y axis
/// let rotation = Rotation3D::rotate_y(45.0);
///
/// // Combine rotations
/// let tilted = Rotation3D::euler(15.0, 30.0, 0.0);
///
/// // Get quaternion for shader
/// let quat = rotation.to_quaternion();
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum Rotation3D {
    /// No rotation (identity quaternion).
    #[default]
    None,

    /// Rotate around an axis by an angle.
    ///
    /// Matches SwiftUI's `rotation3DEffect` API.
    AxisAngle {
        /// Unit vector axis of rotation [x, y, z].
        axis: [f32; 3],
        /// Rotation angle in degrees.
        degrees: f32,
    },

    /// Euler angles applied in XYZ order.
    ///
    /// Suitable for simple rotations where you want to specify
    /// pitch (X), yaw (Y), and roll (Z) independently.
    Euler {
        /// Rotation around X axis in degrees (pitch).
        x: f32,
        /// Rotation around Y axis in degrees (yaw).
        y: f32,
        /// Rotation around Z axis in degrees (roll).
        z: f32,
    },

    /// Direct quaternion for animation interpolation.
    ///
    /// Use this when you need precise control or are interpolating
    /// between rotations using `slerp`.
    Quaternion([f32; 4]),
}

impl Rotation3D {
    /// Creates a rotation around the X axis (pitch).
    ///
    /// Positive angles tilt the top away from the viewer.
    #[inline]
    pub fn rotate_x(degrees: f32) -> Self {
        Self::AxisAngle {
            axis: [1.0, 0.0, 0.0],
            degrees,
        }
    }

    /// Creates a rotation around the Y axis (yaw).
    ///
    /// Positive angles turn the right side away from the viewer.
    /// This is commonly used for card flip animations.
    #[inline]
    pub fn rotate_y(degrees: f32) -> Self {
        Self::AxisAngle {
            axis: [0.0, 1.0, 0.0],
            degrees,
        }
    }

    /// Creates a rotation around the Z axis (roll).
    ///
    /// This is equivalent to 2D rotation. Positive angles rotate clockwise.
    #[inline]
    pub fn rotate_z(degrees: f32) -> Self {
        Self::AxisAngle {
            axis: [0.0, 0.0, 1.0],
            degrees,
        }
    }

    /// Creates an Euler angle rotation.
    ///
    /// Rotations are applied in XYZ order (pitch, then yaw, then roll).
    #[inline]
    pub fn euler(x: f32, y: f32, z: f32) -> Self {
        Self::Euler { x, y, z }
    }

    /// Creates a rotation from an axis and angle.
    ///
    /// The axis does not need to be normalized.
    #[inline]
    pub fn axis_angle(axis: [f32; 3], degrees: f32) -> Self {
        Self::AxisAngle { axis, degrees }
    }

    /// Creates a rotation from a quaternion `[x, y, z, w]`.
    #[inline]
    pub fn from_quaternion(q: [f32; 4]) -> Self {
        Self::Quaternion(q)
    }

    /// Converts to quaternion `[x, y, z, w]` for GPU transmission.
    pub fn to_quaternion(&self) -> [f32; 4] {
        match self {
            Self::None => quaternion::IDENTITY,
            Self::AxisAngle { axis, degrees } => {
                quaternion::axis_angle_to_quaternion(*axis, *degrees)
            }
            Self::Euler { x, y, z } => quaternion::euler_to_quaternion(*x, *y, *z),
            Self::Quaternion(q) => *q,
        }
    }

    /// Returns true if this represents no rotation.
    pub fn is_identity(&self) -> bool {
        match self {
            Self::None => true,
            Self::AxisAngle { degrees, .. } => *degrees == 0.0,
            Self::Euler { x, y, z } => *x == 0.0 && *y == 0.0 && *z == 0.0,
            Self::Quaternion(q) => {
                (q[0].abs() < 1e-6)
                    && (q[1].abs() < 1e-6)
                    && (q[2].abs() < 1e-6)
                    && ((q[3].abs() - 1.0).abs() < 1e-6)
            }
        }
    }

    /// Interpolates between two rotations using spherical linear interpolation.
    ///
    /// This produces smooth rotation along the shortest path.
    ///
    /// # Arguments
    /// * `other` - Target rotation
    /// * `t` - Interpolation factor (0.0 = self, 1.0 = other)
    pub fn slerp(&self, other: &Self, t: f32) -> Self {
        if matches!((self, other), (Self::None, Self::None)) {
            return Self::None;
        }
        let a = self.to_quaternion();
        let b = other.to_quaternion();
        Self::Quaternion(quaternion::slerp(a, b, t))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_is_none() {
        assert_eq!(Rotation3D::default(), Rotation3D::None);
    }

    #[test]
    fn test_none_is_identity() {
        let r = Rotation3D::None;
        assert!(r.is_identity());
        assert_eq!(r.to_quaternion(), quaternion::IDENTITY);
    }

    #[test]
    fn test_rotate_x() {
        let r = Rotation3D::rotate_x(90.0);
        assert!(!r.is_identity());
    }

    #[test]
    fn test_rotate_y() {
        let r = Rotation3D::rotate_y(45.0);
        let q = r.to_quaternion();
        // Y rotation should have y and w components
        assert!(q[1].abs() > 0.1);
        assert!(q[3].abs() > 0.1);
    }

    #[test]
    fn test_rotate_z() {
        let r = Rotation3D::rotate_z(30.0);
        assert!(!r.is_identity());
    }

    #[test]
    fn test_euler() {
        let r = Rotation3D::euler(0.0, 45.0, 0.0);
        let expected = Rotation3D::rotate_y(45.0);

        let q1 = r.to_quaternion();
        let q2 = expected.to_quaternion();

        for i in 0..4 {
            assert!((q1[i] - q2[i]).abs() < 1e-5);
        }
    }

    #[test]
    fn test_slerp_endpoints() {
        let a = Rotation3D::None;
        let b = Rotation3D::rotate_y(90.0);

        let t0 = a.slerp(&b, 0.0);
        let t1 = a.slerp(&b, 1.0);

        let q0 = t0.to_quaternion();
        let q1 = t1.to_quaternion();
        let qa = a.to_quaternion();
        let qb = b.to_quaternion();

        for i in 0..4 {
            assert!((q0[i] - qa[i]).abs() < 1e-5);
            assert!((q1[i] - qb[i]).abs() < 1e-5);
        }
    }

    #[test]
    fn test_slerp_midpoint() {
        let a = Rotation3D::None;
        let b = Rotation3D::rotate_y(90.0);
        let mid = a.slerp(&b, 0.5);

        // Should be approximately 45 degrees around Y
        let expected = Rotation3D::rotate_y(45.0);
        let q_mid = mid.to_quaternion();
        let q_exp = expected.to_quaternion();

        for i in 0..4 {
            assert!((q_mid[i] - q_exp[i]).abs() < 1e-5);
        }
    }

    #[test]
    fn test_zero_rotation_is_identity() {
        assert!(Rotation3D::rotate_x(0.0).is_identity());
        assert!(Rotation3D::euler(0.0, 0.0, 0.0).is_identity());
        assert!(Rotation3D::axis_angle([1.0, 0.0, 0.0], 0.0).is_identity());
        assert!(Rotation3D::Quaternion([0.0, 0.0, 0.0, -1.0]).is_identity());
    }

    #[test]
    fn test_slerp_none_preserves_none() {
        assert_eq!(
            Rotation3D::None.slerp(&Rotation3D::None, 0.5),
            Rotation3D::None
        );
    }
}
