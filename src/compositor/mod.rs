//! Render graph and pass management.
//!
//! The compositor orchestrates the rendering process:
//! - Building the render graph from the view hierarchy
//! - Managing render passes (scene, blur, composite)
//! - Handling offscreen render targets

/// The compositor orchestrates rendering passes.
pub struct Compositor {
    /// Whether glass effects are enabled
    glass_enabled: bool,
}

impl Compositor {
    /// Creates a new compositor.
    pub fn new() -> Self {
        Self {
            glass_enabled: true,
        }
    }

    /// Enables or disables glass effects.
    pub fn set_glass_enabled(&mut self, enabled: bool) {
        self.glass_enabled = enabled;
    }

    /// Returns whether glass effects are enabled.
    pub fn glass_enabled(&self) -> bool {
        self.glass_enabled
    }
}

impl Default for Compositor {
    fn default() -> Self {
        Self::new()
    }
}
