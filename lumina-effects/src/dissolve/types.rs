//! Dissolve effect type definitions.

/// Type of dissolution effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DissolveType {
    /// Random noise-based fade
    Dissolve,
    /// Bottom-to-top with fire colors at edge
    Burn,
    /// Radial explosion from center
    Explode,
}
