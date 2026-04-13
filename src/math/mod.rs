//! Pure math utilities.
//!
//! This module contains logic that can be tested in isolation:
//! - Gaussian blur weight calculation
//! - Color space conversions
//! - Spring physics simulation (1D and 2D)
//! - Timing functions (easing curves, cubic bezier)
//! - Keyframe animations (multi-step sequences)
//! - Animation events and callbacks
//! - 3D to 2D projection for game UI
//! - Quaternion math for 3D rotations
//! - SDF functions (Rust mirrors of WGSL shaders for correctness testing)

pub mod animation_events;
mod blur;
pub mod material;
pub mod sdf;
pub mod keyframe;
pub mod projection;
pub mod quaternion;
mod spring;
pub mod timing;

pub use animation_events::{
    animation_signal, AnimationCallbacks, AnimationEvent, AnimationSignal, WithCallbacks,
};
pub use blur::{calculate_gaussian_weights, gaussian_radius};
pub use keyframe::{keyframes, Interpolate, Keyframe, KeyframeAnimation, RepeatMode};
pub use projection::{distance_scale, world_to_screen};
pub use spring::{spring_step, Spring, Spring1D};
pub use timing::{lerp_with_timing, CubicBezier, TimedAnimation, TimingFunction};
