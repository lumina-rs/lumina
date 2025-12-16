//! Memory utilities for embedded and performance-critical code.
//!
//! This module provides memory management primitives optimized for embedded systems
//! and real-time rendering scenarios where predictable memory usage is essential.
//!
//! # Overview
//!
//! - [`StaticQuadBuffer`]: Fixed-size buffer for quad instances without heap allocation
//! - [`FrameAllocator`]: Bump allocator for frame-temporary data with O(1) reset
//! - [`ObjectPool`]: Generational handle-based pool for reusable allocations
//!
//! # Design Philosophy
//!
//! All implementations are 100% safe Rust with no `UnsafeCell` or raw pointer arithmetic.
//! This aligns with Lumina's `#![deny(unsafe_code)]` mandate for the public API.
//!
//! # Example: Embedded Rendering Loop
//!
//! ```
//! use lumina::memory::{StaticQuadBuffer, FrameAllocator};
//! use lumina::QuadInstance;
//!
//! // Fixed-size buffer for UI elements (no heap allocation after initialization)
//! let mut quads: StaticQuadBuffer<100> = StaticQuadBuffer::new();
//!
//! // Frame allocator for temporary data
//! let mut frame_alloc = FrameAllocator::new(64 * 1024); // 64KB
//!
//! // Render loop
//! loop {
//!     // Build frame
//!     quads.push(QuadInstance::DEFAULT.at(10.0, 10.0).size(100.0, 50.0)).unwrap();
//!
//!     // Use frame allocator for temporary computations
//!     if let Some(alloc) = frame_alloc.alloc(256, 8) {
//!         let data = frame_alloc.get_mut(alloc);
//!         // ... use temporary buffer ...
//!     }
//!
//!     // Render quads.as_slice() ...
//!
//!     // Reset for next frame (O(1) operations)
//!     quads.clear();
//!     frame_alloc.reset();
//! #   break; // Exit for doctest
//! }
//! ```

mod pool;

pub use pool::{
    BufferFullError, FrameAllocation, FrameAllocator, ObjectPool, PoolHandle, StaticQuadBuffer,
};
