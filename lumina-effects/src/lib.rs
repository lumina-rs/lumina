//! # lumina-effects
//!
//! Compiz-style compositor effects for Lumina.
//!
//! This crate provides visual effects for window compositors:
//!
//! - **Wobbly Windows**: Mesh deformation during window drag
//! - **Magic Lamp**: Genie-style minimize/restore animation
//! - **Dissolve Effects**: Burn, dissolve, explode on close
//! - **Particles**: Fire, debris, sparks for enhanced effects
//!
//! # Usage
//!
//! ```ignore
//! use lumina::effects::{EffectRegistry, EffectConfig, EffectId};
//! use lumina_effects::{WobblyEffect, WobblyConfig};
//!
//! // Register the effect
//! let mut registry = EffectRegistry::new();
//! registry.register_effect(|| Box::new(WobblyEffect::new(WobblyConfig::default())));
//!
//! // Enable it
//! let config = EffectConfig::new().enable(EffectId::Wobbly);
//! registry.set_config(config);
//! ```
//!
//! # Feature Flags
//!
//! - `wobbly` (default): Wobbly windows effect
//! - `magic-lamp` (default): Magic lamp minimize effect
//! - `dissolve` (default): Dissolution effects
//! - `particles`: Particle system for enhanced visuals
//! - `all`: Enable all features

#![warn(missing_docs)]
#![warn(clippy::all)]
#![deny(unsafe_code)]

// Core mesh deformation system (used by wobbly and magic-lamp)
pub mod mesh;

// Individual effects (feature-gated)
#[cfg(feature = "wobbly")]
pub mod wobbly;

#[cfg(feature = "magic-lamp")]
pub mod magic_lamp;

#[cfg(feature = "dissolve")]
pub mod dissolve;

#[cfg(feature = "particles")]
pub mod particles;

// Re-exports for convenience
pub use mesh::{MeshGrid, Spring};

#[cfg(feature = "wobbly")]
pub use wobbly::{WobblyConfig, WobblyEffect};

#[cfg(feature = "magic-lamp")]
pub use magic_lamp::{MagicLampConfig, MagicLampEffect};

#[cfg(feature = "dissolve")]
pub use dissolve::{DissolveConfig, DissolveEffect, DissolveType};

#[cfg(feature = "particles")]
pub use particles::{Particle, ParticleEmitter, ParticleSystem};
