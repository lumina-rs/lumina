//! Pure math utilities.
//!
//! This module contains logic that can be tested in isolation:
//! - Gaussian blur weight calculation
//! - Color space conversions
//! - Spring physics simulation

mod blur;
mod spring;

pub use blur::calculate_gaussian_weights;
pub use spring::Spring;
