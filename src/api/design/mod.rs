//! Design tokens: the named scales a UI is built from instead of literals.
//!
//! A type ramp, a spacing scale, a radius scale, a density, and a motion
//! profile describe *how* text, rhythm, and motion reach the screen. They are
//! language-neutral mechanics every framework on Lumina needs, so they live
//! here rather than being reinvented above it; the values a particular design
//! language chooses for them belong to that framework's themes.
//!
//! [`DesignTokens`] bundles one of each.

mod density;
mod motion_profile;
mod radius;
mod space;
mod tokens;
mod type_ramp;

pub use density::{Density, TextDensity};
pub use motion_profile::MotionProfile;
pub use radius::{Radius, RadiusScale};
pub use space::{Space, SpacingScale};
pub use tokens::DesignTokens;
pub use type_ramp::{
    TextMetrics, TextTier, TextTierStyle, TextWeightRole, TypeRamp, TypeScale, font_weight_from_u16,
};
