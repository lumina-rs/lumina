//! Pure math utilities.
//!
//! This module contains logic that can be tested in isolation:
//! - Gaussian blur weight calculation
//! - Color space conversions
//! - Spring physics simulation (1D and 2D)
//! - 3D to 2D projection for game UI

mod blur;
pub mod projection;
mod spring;

pub use blur::calculate_gaussian_weights;
pub use projection::{distance_scale, world_to_screen};
pub use spring::{spring_step, Spring, Spring1D};
