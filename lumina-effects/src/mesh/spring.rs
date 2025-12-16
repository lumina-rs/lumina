//! Spring connections between mesh vertices.

/// A spring connection between two vertices in the mesh.
///
/// Springs apply forces to maintain their rest length, creating
/// the elastic behavior needed for wobbly windows.
#[derive(Debug, Clone, Copy)]
pub struct Spring {
    /// Index of first vertex
    pub a: usize,
    /// Index of second vertex
    pub b: usize,
    /// Distance at rest (natural length)
    pub rest_length: f32,
}

impl Spring {
    /// Create a new spring between two vertices.
    #[inline]
    pub fn new(a: usize, b: usize, rest_length: f32) -> Self {
        Self { a, b, rest_length }
    }

    /// Calculate the force magnitude for a given displacement.
    ///
    /// Uses Hooke's law: F = -k * (length - rest_length)
    #[inline]
    pub fn force(&self, current_length: f32, spring_k: f32) -> f32 {
        spring_k * (current_length - self.rest_length)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_at_rest() {
        let spring = Spring::new(0, 1, 10.0);
        let force = spring.force(10.0, 8.0);
        assert!((force - 0.0).abs() < 0.001);
    }

    #[test]
    fn spring_stretched() {
        let spring = Spring::new(0, 1, 10.0);
        let force = spring.force(15.0, 8.0);
        // Stretched by 5 units, k=8: F = 8 * 5 = 40
        assert!((force - 40.0).abs() < 0.001);
    }

    #[test]
    fn spring_compressed() {
        let spring = Spring::new(0, 1, 10.0);
        let force = spring.force(5.0, 8.0);
        // Compressed by 5 units: F = 8 * -5 = -40
        assert!((force - (-40.0)).abs() < 0.001);
    }
}
