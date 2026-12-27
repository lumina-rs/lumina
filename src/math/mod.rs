//! Pure math utilities.
//!
//! This module contains logic that can be tested in isolation:
//! - Gaussian blur weight calculation
//! - CSS corner-radius normalization
//! - Color space conversions and CIEDE2000 colour difference
//! - Spring physics simulation (1D and 2D)
//! - Timing functions (easing curves, cubic bezier)
//! - Keyframe animations (multi-step sequences)
//! - Animation events and callbacks
//! - 3D to 2D projection for game UI
//! - Quaternion math for 3D rotations
//! - SDF functions (Rust mirrors of WGSL shaders for correctness testing)
//! - The coverage text blends with on a target that mixes light

pub mod animation_events;
pub mod blend;
mod blur;
pub mod color_difference;
#[doc(hidden)]
pub mod color_gamut;
pub mod corner_radius;
#[doc(hidden)]
pub mod glyph_dilation;
#[doc(hidden)]
pub mod hdr_transfer;
pub mod keyframe;
#[doc(hidden)]
pub mod material;
#[doc(hidden)]
pub mod path;
#[doc(hidden)]
pub mod path_sdf;
pub mod pixel_snap;
pub mod projection;
pub mod quaternion;
#[doc(hidden)]
pub mod sdf;
mod spring;
#[doc(hidden)]
pub mod text_blend;
pub mod timing;
pub mod transform;
pub(crate) mod transform3d;

pub use animation_events::{
    AnimationCallbacks, AnimationEvent, AnimationSignal, WithCallbacks, animation_signal,
};
pub use blur::{calculate_gaussian_weights, gaussian_radius};
pub use color_difference::{Lab, ciede2000};
pub use corner_radius::normalize_corner_radii;
pub use keyframe::{Interpolate, Keyframe, KeyframeAnimation, RepeatMode, keyframes};
pub use pixel_snap::snap_rect_to_device;
pub use projection::{distance_scale, world_to_screen};
pub use spring::{Spring, Spring1D, spring_step};
pub use timing::{CubicBezier, TimedAnimation, TimingFunction, lerp_with_timing};
pub use transform::anchored_scale_offset;
