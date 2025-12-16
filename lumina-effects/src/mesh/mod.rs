//! Mesh deformation system for window effects.
//!
//! This module provides shared infrastructure for effects that deform
//! window geometry, like wobbly windows and magic lamp.
//!
//! # Architecture
//!
//! A [`MeshGrid`] divides a window into an NxN grid of vertices connected
//! by [`Spring`] constraints. Physics simulation (Verlet integration) makes
//! vertices respond to forces while maintaining structural integrity.
//!
//! ```text
//! ┌──●──●──●──┐
//! │  │╲ │╲ │  │
//! ●──●──●──●──●
//! │  │╲ │╲ │  │
//! ●──●──●──●──●
//! │  │╲ │╲ │  │
//! └──●──●──●──┘
//!
//! ● = vertex
//! ─ = horizontal spring
//! │ = vertical spring
//! ╲ = diagonal spring (optional)
//! ```

mod grid;
mod spring;

pub use grid::MeshGrid;
pub use spring::Spring;

/// Default mesh resolution (8x8 grid = 64 vertices).
pub const DEFAULT_RESOLUTION: usize = 8;

/// Default spring stiffness.
pub const DEFAULT_SPRING_K: f32 = 8.0;

/// Default damping factor.
pub const DEFAULT_DAMPING: f32 = 4.0;

/// Default velocity threshold for settling detection.
pub const DEFAULT_SETTLE_THRESHOLD: f32 = 0.1;
