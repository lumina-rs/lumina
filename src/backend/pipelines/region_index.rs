//! Validated region indices for safe GPU buffer access.
//!
//! This module provides type-safe region indices that prevent:
//! - Out-of-bounds buffer access
//! - Use of stale indices from previous frames
//! - Mismatched prepare/use of region uniforms
//!
//! # Usage
//!
//! ```ignore
//! // Allocate indices during uniform preparation
//! let indices = allocator.allocate_batch(uniforms.len())?;
//!
//! // Use indices during rendering - type system ensures validity
//! for idx in &indices {
//!     pipeline.encode_composite_with_region_index(encoder, *idx, ...);
//! }
//!
//! // Start new frame - all previous indices become invalid
//! allocator.begin_frame();
//! ```

/// A validated index into the region uniform buffer.
///
/// This type can only be created through [`RegionIndexAllocator`], ensuring that:
/// - The index is within the buffer's capacity
/// - The index is from the current frame (not stale)
///
/// The index carries a generation number that is checked when used, preventing
/// accidental use of indices from previous frames.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RegionIndex {
    index: usize,
    generation: u32,
}

impl RegionIndex {
    /// Returns the raw index value.
    ///
    /// This is the offset into the region uniform buffer.
    #[inline]
    pub fn index(&self) -> usize {
        self.index
    }

    /// Returns the generation this index was created in.
    #[inline]
    pub(crate) fn generation(&self) -> u32 {
        self.generation
    }
}

/// Allocates and validates region indices for GPU buffer access.
///
/// # Frame Lifecycle
///
/// 1. Call [`begin_frame()`](Self::begin_frame) at the start of each frame
/// 2. Allocate indices with [`allocate()`](Self::allocate) or [`allocate_batch()`](Self::allocate_batch)
/// 3. Use the returned [`RegionIndex`] values for rendering
/// 4. At end of frame, indices automatically become invalid for next frame
///
/// # Generation Tracking
///
/// Each frame has a unique generation number. When you call `begin_frame()`,
/// the generation increments and all previously allocated indices become stale.
/// Attempting to validate a stale index returns an error.
#[derive(Debug)]
pub struct RegionIndexAllocator {
    generation: u32,
    count: usize,
    capacity: usize,
}

impl RegionIndexAllocator {
    /// Creates a new allocator with the specified capacity.
    ///
    /// The capacity should match the region uniform buffer size.
    pub fn new(capacity: usize) -> Self {
        Self {
            generation: 0,
            count: 0,
            capacity,
        }
    }

    /// Resizes the allocator to match a resized uniform buffer.
    ///
    /// The generation is preserved, so indices handed out this frame stay
    /// detectable as stale next frame — a reset to generation 0 could alias
    /// with indices from the pipeline's first frame.
    pub fn set_capacity(&mut self, capacity: usize) {
        self.capacity = capacity;
        self.count = self.count.min(capacity);
    }

    /// Returns the number of indices allocated in the current frame.
    #[cfg(test)]
    pub fn allocated_count(&self) -> usize {
        self.count
    }

    /// Returns the current generation number.
    #[cfg(test)]
    pub fn generation(&self) -> u32 {
        self.generation
    }

    /// Resets for a new frame, invalidating all previously allocated indices.
    ///
    /// Must be called at the start of each frame before allocating new indices.
    pub fn begin_frame(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.count = 0;
    }

    /// Allocates a single region index.
    ///
    /// # Errors
    ///
    /// Returns [`RegionCapacityError`] if the capacity has been exceeded.
    #[cfg(test)]
    pub fn allocate(&mut self) -> Result<RegionIndex, RegionCapacityError> {
        if self.count >= self.capacity {
            return Err(RegionCapacityError {
                requested: self.count + 1,
                capacity: self.capacity,
            });
        }
        let idx = RegionIndex {
            index: self.count,
            generation: self.generation,
        };
        self.count += 1;
        Ok(idx)
    }

    /// Allocates multiple region indices in a batch.
    ///
    /// More efficient than calling [`allocate()`](Self::allocate) in a loop
    /// as it performs a single capacity check.
    ///
    /// # Errors
    ///
    /// Returns [`RegionCapacityError`] if the requested count would exceed capacity.
    pub fn allocate_batch(
        &mut self,
        count: usize,
    ) -> Result<Vec<RegionIndex>, RegionCapacityError> {
        if self.count + count > self.capacity {
            return Err(RegionCapacityError {
                requested: self.count + count,
                capacity: self.capacity,
            });
        }

        let indices = (0..count)
            .map(|i| RegionIndex {
                index: self.count + i,
                generation: self.generation,
            })
            .collect();

        self.count += count;
        Ok(indices)
    }

    /// Validates that a [`RegionIndex`] is from the current frame.
    ///
    /// # Errors
    ///
    /// Returns [`StaleRegionIndexError`] if the index is from a previous frame.
    #[cfg(test)]
    pub fn validate(&self, idx: RegionIndex) -> Result<usize, StaleRegionIndexError> {
        if idx.generation() != self.generation {
            return Err(StaleRegionIndexError {
                expected_generation: self.generation,
                actual_generation: idx.generation(),
                index: idx.index(),
            });
        }
        Ok(idx.index())
    }

    /// Validates a [`RegionIndex`] in debug builds, panics if stale.
    ///
    /// In release builds, returns the index without validation.
    /// Use this for performance-critical paths where you're confident
    /// the index is valid.
    #[inline]
    pub fn validate_unchecked(&self, idx: RegionIndex) -> usize {
        debug_assert_eq!(
            idx.generation(),
            self.generation,
            "Stale RegionIndex from generation {} (current: {})",
            idx.generation(),
            self.generation
        );
        idx.index()
    }
}

/// Error returned when region buffer capacity is exceeded.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct RegionCapacityError {
    /// Number of regions requested (or total after allocation).
    pub requested: usize,
    /// Maximum capacity of the region buffer.
    pub capacity: usize,
}

impl std::fmt::Display for RegionCapacityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "region buffer capacity exceeded: requested {} but capacity is {}",
            self.requested, self.capacity
        )
    }
}

impl std::error::Error for RegionCapacityError {}

/// Error returned when using a stale region index from a previous frame.
#[cfg(test)]
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct StaleRegionIndexError {
    /// The generation expected (current frame).
    pub expected_generation: u32,
    /// The generation of the stale index.
    pub actual_generation: u32,
    /// The index value that was stale.
    pub index: usize,
}

#[cfg(test)]
impl std::fmt::Display for StaleRegionIndexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "stale region index {} from generation {} (current generation: {})",
            self.index, self.actual_generation, self.expected_generation
        )
    }
}

#[cfg(test)]
impl std::error::Error for StaleRegionIndexError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allocate_within_capacity() {
        let mut alloc = RegionIndexAllocator::new(3);
        assert!(alloc.allocate().is_ok());
        assert!(alloc.allocate().is_ok());
        assert!(alloc.allocate().is_ok());
        assert_eq!(alloc.allocated_count(), 3);
    }

    #[test]
    fn allocate_exceeds_capacity() {
        let mut alloc = RegionIndexAllocator::new(2);
        assert!(alloc.allocate().is_ok());
        assert!(alloc.allocate().is_ok());
        let err = alloc.allocate().unwrap_err();
        assert_eq!(err.requested, 3);
        assert_eq!(err.capacity, 2);
    }

    #[test]
    fn allocate_batch_within_capacity() {
        let mut alloc = RegionIndexAllocator::new(5);
        let indices = alloc.allocate_batch(3).unwrap();
        assert_eq!(indices.len(), 3);
        assert_eq!(indices[0].index(), 0);
        assert_eq!(indices[1].index(), 1);
        assert_eq!(indices[2].index(), 2);
        assert_eq!(alloc.allocated_count(), 3);
    }

    #[test]
    fn allocate_batch_exceeds_capacity() {
        let mut alloc = RegionIndexAllocator::new(3);
        let err = alloc.allocate_batch(5).unwrap_err();
        assert_eq!(err.requested, 5);
        assert_eq!(err.capacity, 3);
    }

    #[test]
    fn validate_current_generation() {
        let mut alloc = RegionIndexAllocator::new(10);
        let idx = alloc.allocate().unwrap();
        assert!(alloc.validate(idx).is_ok());
        assert_eq!(alloc.validate(idx).unwrap(), 0);
    }

    #[test]
    fn validate_stale_index() {
        let mut alloc = RegionIndexAllocator::new(10);
        let idx = alloc.allocate().unwrap();

        // Start new frame
        alloc.begin_frame();

        // Old index is now stale
        let err = alloc.validate(idx).unwrap_err();
        assert_eq!(err.index, 0);
        assert_ne!(err.expected_generation, err.actual_generation);
    }

    #[test]
    fn begin_frame_resets_count() {
        let mut alloc = RegionIndexAllocator::new(10);
        alloc.allocate().unwrap();
        alloc.allocate().unwrap();
        assert_eq!(alloc.allocated_count(), 2);

        alloc.begin_frame();
        assert_eq!(alloc.allocated_count(), 0);
    }

    #[test]
    fn generation_increments_on_begin_frame() {
        let mut alloc = RegionIndexAllocator::new(10);
        let gen0 = alloc.generation();

        alloc.begin_frame();
        let gen1 = alloc.generation();

        alloc.begin_frame();
        let gen2 = alloc.generation();

        assert_ne!(gen0, gen1);
        assert_ne!(gen1, gen2);
    }

    #[test]
    fn indices_have_correct_generation() {
        let mut alloc = RegionIndexAllocator::new(10);
        let idx1 = alloc.allocate().unwrap();
        assert_eq!(idx1.generation(), alloc.generation());

        alloc.begin_frame();
        let idx2 = alloc.allocate().unwrap();
        assert_eq!(idx2.generation(), alloc.generation());

        // Different generations
        assert_ne!(idx1.generation(), idx2.generation());
    }

    #[test]
    fn mixed_batch_and_single_allocation() {
        let mut alloc = RegionIndexAllocator::new(10);

        // Allocate 3 in batch
        let batch = alloc.allocate_batch(3).unwrap();
        assert_eq!(batch.len(), 3);

        // Allocate 2 more individually
        let single1 = alloc.allocate().unwrap();
        let single2 = alloc.allocate().unwrap();

        assert_eq!(batch[0].index(), 0);
        assert_eq!(batch[1].index(), 1);
        assert_eq!(batch[2].index(), 2);
        assert_eq!(single1.index(), 3);
        assert_eq!(single2.index(), 4);

        assert_eq!(alloc.allocated_count(), 5);
    }
}
