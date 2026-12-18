//! Debug visualization modes for GPU-side rendering diagnostics.
//!
//! When enabled, the fragment shader replaces its normal output with
//! diagnostic colors based on the selected mode. This lets developers
//! visualize GPU-side state (z-index, render layers, material IDs,
//! wireframe) without separate tooling.
//!
//! Gated by the `debug-overlay` feature flag.
//!
//! # Usage
//!
//! ```ignore
//! use lumina::compositor::DebugOverlayMode;
//!
//! compositor.set_debug_overlay(DebugOverlayMode::ZIndexHeatmap);
//! // ... render frame — shapes are colored by z-index
//! compositor.set_debug_overlay(DebugOverlayMode::None);
//! // ... back to normal rendering
//! ```

/// Debug visualization modes.
///
/// Each variant replaces the fragment shader's normal color output with
/// a diagnostic visualization. The `None` variant (default) renders normally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[non_exhaustive]
pub enum DebugOverlayMode {
    /// Normal rendering (no debug overlay).
    #[default]
    None,
    /// Color quads by z-index (blue=back, red=front).
    ///
    /// Maps z-index linearly to a blue→cyan→green→yellow→red gradient.
    ZIndexHeatmap,
    /// Color by render layer assignment (Background, Foreground, Overlay).
    RenderLayerView,
    /// Color by material_id (unique color per material).
    MaterialIdView,
    /// Show SDF wireframe (edge distance visualization).
    ///
    /// Bright lines at SDF distance = 0 (the shape edge), fading outward.
    Wireframe,
}

impl DebugOverlayMode {
    /// Converts to the u32 value written to the shader uniform.
    ///
    /// Must match the constants in `sdf.wgsl`:
    /// - 0 = None
    /// - 1 = ZIndexHeatmap
    /// - 2 = RenderLayerView
    /// - 3 = MaterialIdView
    /// - 4 = Wireframe
    pub fn to_shader_value(self) -> u32 {
        match self {
            Self::None => 0,
            Self::ZIndexHeatmap => 1,
            Self::RenderLayerView => 2,
            Self::MaterialIdView => 3,
            Self::Wireframe => 4,
        }
    }

    /// Creates from a shader u32 value. Returns `None` for invalid values.
    pub fn from_shader_value(value: u32) -> Option<Self> {
        match value {
            0 => Some(Self::None),
            1 => Some(Self::ZIndexHeatmap),
            2 => Some(Self::RenderLayerView),
            3 => Some(Self::MaterialIdView),
            4 => Some(Self::Wireframe),
            _ => Option::None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_none() {
        assert_eq!(DebugOverlayMode::default(), DebugOverlayMode::None);
    }

    #[test]
    fn shader_value_roundtrip() {
        for mode in [
            DebugOverlayMode::None,
            DebugOverlayMode::ZIndexHeatmap,
            DebugOverlayMode::RenderLayerView,
            DebugOverlayMode::MaterialIdView,
            DebugOverlayMode::Wireframe,
        ] {
            let value = mode.to_shader_value();
            let roundtripped = DebugOverlayMode::from_shader_value(value);
            assert_eq!(roundtripped, Some(mode), "Failed for mode: {:?}", mode);
        }
    }

    #[test]
    fn invalid_shader_value_returns_none() {
        assert_eq!(DebugOverlayMode::from_shader_value(5), Option::None);
        assert_eq!(DebugOverlayMode::from_shader_value(99), Option::None);
    }

    #[test]
    fn shader_values_are_sequential() {
        assert_eq!(DebugOverlayMode::None.to_shader_value(), 0);
        assert_eq!(DebugOverlayMode::ZIndexHeatmap.to_shader_value(), 1);
        assert_eq!(DebugOverlayMode::RenderLayerView.to_shader_value(), 2);
        assert_eq!(DebugOverlayMode::MaterialIdView.to_shader_value(), 3);
        assert_eq!(DebugOverlayMode::Wireframe.to_shader_value(), 4);
    }
}
