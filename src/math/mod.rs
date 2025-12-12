//! Pure math utilities.
//!
//! This module contains logic that can be tested in isolation:
//! - Gaussian blur weight calculation
//! - Color space conversions
//! - Spring physics simulation (1D and 2D)

mod blur;
mod spring;

pub use blur::calculate_gaussian_weights;
pub use spring::{spring_step, Spring, Spring1D};
