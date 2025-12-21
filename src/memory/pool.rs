//! Memory pool implementations for reduced allocation overhead.
//!
//! Embedded systems benefit from predictable memory usage.
//! All implementations are 100% safe Rust - no UnsafeCell or raw pointers.

use crate::backend::buffers::QuadInstance;

// =============================================================================
// StaticQuadBuffer - Fixed-size buffer for embedded rendering
// =============================================================================

/// Error returned when a [`StaticQuadBuffer`] is full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BufferFullError;

impl std::fmt::Display for BufferFullError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "static buffer is full")
    }
}

impl std::error::Error for BufferFullError {}

/// A fixed-size buffer for quad instances that avoids heap allocation after initialization.
///
/// This is useful for embedded systems where dynamic allocation is undesirable
/// or when you want to pre-allocate a known maximum number of UI elements.
///
/// # Const Generic
///
/// The buffer size `N` is a const generic, allowing compile-time size specification:
///
/// ```
/// use lumina::memory::StaticQuadBuffer;
///
/// // Small UI with at most 50 elements
/// let small: StaticQuadBuffer<50> = StaticQuadBuffer::new();
///
/// // Larger UI with up to 1000 elements
/// let large: StaticQuadBuffer<1000> = StaticQuadBuffer::new();
/// ```
///
/// # Example
///
/// ```
/// use lumina::memory::{StaticQuadBuffer, BufferFullError};
/// use lumina::QuadInstance;
///
/// let mut buffer: StaticQuadBuffer<10> = StaticQuadBuffer::new();
///
/// // Add elements
/// buffer.push(QuadInstance::DEFAULT.at(0.0, 0.0)).unwrap();
/// buffer.push(QuadInstance::DEFAULT.at(100.0, 0.0)).unwrap();
///
/// assert_eq!(buffer.len(), 2);
///
/// // Render using the slice
/// let quads = buffer.as_slice();
/// assert_eq!(quads.len(), 2);
///
/// // Clear for next frame
/// buffer.clear();
/// assert_eq!(buffer.len(), 0);
/// ```
pub struct StaticQuadBuffer<const N: usize> {
    quads: [QuadInstance; N],
    count: usize,
}

impl<const N: usize> StaticQuadBuffer<N> {
    /// Creates a new empty buffer.
    ///
    /// This is a `const fn` so it can be used in static or const contexts.
    pub const fn new() -> Self {
        Self {
            quads: [QuadInstance::DEFAULT; N],
            count: 0,
        }
    }

    /// Returns the maximum capacity of this buffer.
    #[inline]
    pub const fn capacity(&self) -> usize {
        N
    }

    /// Returns the current number of quads in the buffer.
    #[inline]
    pub const fn len(&self) -> usize {
        self.count
    }

    /// Returns `true` if the buffer contains no quads.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Returns `true` if the buffer is at capacity.
    #[inline]
    pub const fn is_full(&self) -> bool {
        self.count >= N
    }

    /// Pushes a quad to the buffer.
    ///
    /// Returns `Err(BufferFullError)` if the buffer is at capacity.
    #[inline]
    pub fn push(&mut self, quad: QuadInstance) -> Result<(), BufferFullError> {
        if self.count >= N {
            return Err(BufferFullError);
        }
        self.quads[self.count] = quad;
        self.count += 1;
        Ok(())
    }

    /// Clears the buffer, resetting the count to zero.
    ///
    /// This is an O(1) operation that does not zero the underlying memory.
    #[inline]
    pub fn clear(&mut self) {
        self.count = 0;
    }

    /// Returns a slice of the quads currently in the buffer.
    #[inline]
    pub fn as_slice(&self) -> &[QuadInstance] {
        &self.quads[..self.count]
    }

    /// Returns a mutable slice of the quads currently in the buffer.
    #[inline]
    pub fn as_mut_slice(&mut self) -> &mut [QuadInstance] {
        &mut self.quads[..self.count]
    }

    /// Returns a reference to the quad at the given index, if valid.
    #[inline]
    pub fn get(&self, index: usize) -> Option<&QuadInstance> {
        if index < self.count {
            Some(&self.quads[index])
        } else {
            None
        }
    }

    /// Returns a mutable reference to the quad at the given index, if valid.
    #[inline]
    pub fn get_mut(&mut self, index: usize) -> Option<&mut QuadInstance> {
        if index < self.count {
            Some(&mut self.quads[index])
        } else {
            None
        }
    }
}

impl<const N: usize> Default for StaticQuadBuffer<N> {
    fn default() -> Self {
        Self::new()
    }
}

// =============================================================================
// FrameAllocator - Bump allocator for frame-temporary data
// =============================================================================

/// Handle to an allocation within a [`FrameAllocator`].
///
/// This is an index-based handle rather than a raw pointer, ensuring safety.
/// The allocation is valid until [`FrameAllocator::reset`] is called.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrameAllocation {
    start: usize,
    len: usize,
}

impl FrameAllocation {
    /// Returns the length of this allocation in bytes.
    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Returns `true` if this allocation has zero length.
    #[inline]
    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Returns the start offset of this allocation within the allocator's buffer.
    ///
    /// This is primarily useful for debugging or advanced use cases.
    #[inline]
    pub const fn start(&self) -> usize {
        self.start
    }
}

/// A simple bump allocator for frame-temporary data.
///
/// This allocator is designed for data that lives only for a single frame.
/// At the end of each frame, call [`reset`](Self::reset) to reclaim all memory
/// in O(1) time without running destructors.
///
/// # Safety
///
/// This implementation uses index-based handles ([`FrameAllocation`]) instead of
/// raw pointers, making it 100% safe Rust with no `UnsafeCell`.
///
/// # Example
///
/// ```
/// use lumina::memory::FrameAllocator;
///
/// let mut alloc = FrameAllocator::new(1024); // 1KB buffer
///
/// // Allocate some temporary data
/// let handle = alloc.alloc(64, 8).expect("allocation failed");
/// assert_eq!(handle.len(), 64);
///
/// // Write to the allocation
/// let data = alloc.get_mut(handle);
/// data[0] = 42;
///
/// // Read it back
/// assert_eq!(alloc.get(handle)[0], 42);
///
/// // Reset for next frame (O(1))
/// alloc.reset();
/// assert_eq!(alloc.used(), 0);
/// ```
pub struct FrameAllocator {
    buffer: Vec<u8>,
    offset: usize,
}

impl FrameAllocator {
    /// Creates a new frame allocator with the given capacity in bytes.
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::memory::FrameAllocator;
    ///
    /// let alloc = FrameAllocator::new(64 * 1024); // 64KB
    /// assert_eq!(alloc.capacity(), 64 * 1024);
    /// ```
    pub fn new(capacity: usize) -> Self {
        Self {
            buffer: vec![0u8; capacity],
            offset: 0,
        }
    }

    /// Returns the total capacity of this allocator in bytes.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.buffer.len()
    }

    /// Returns the number of bytes currently allocated.
    #[inline]
    pub fn used(&self) -> usize {
        self.offset
    }

    /// Returns the number of bytes remaining.
    #[inline]
    pub fn remaining(&self) -> usize {
        self.buffer.len().saturating_sub(self.offset)
    }

    /// Allocates `size` bytes with the given alignment.
    ///
    /// Returns `None` if there isn't enough space remaining.
    ///
    /// # Arguments
    ///
    /// * `size` - Number of bytes to allocate
    /// * `align` - Required alignment (must be a power of 2)
    ///
    /// # Example
    ///
    /// ```
    /// use lumina::memory::FrameAllocator;
    ///
    /// let mut alloc = FrameAllocator::new(1024);
    ///
    /// // Allocate 64 bytes with 8-byte alignment
    /// let handle = alloc.alloc(64, 8).unwrap();
    /// assert_eq!(handle.len(), 64);
    /// assert_eq!(handle.start() % 8, 0); // Properly aligned
    /// ```
    pub fn alloc(&mut self, size: usize, align: usize) -> Option<FrameAllocation> {
        debug_assert!(align.is_power_of_two(), "alignment must be a power of 2");

        // Align offset up
        let aligned = (self.offset + align - 1) & !(align - 1);

        if aligned + size > self.buffer.len() {
            return None;
        }

        let alloc = FrameAllocation {
            start: aligned,
            len: size,
        };
        self.offset = aligned + size;
        Some(alloc)
    }

    /// Returns a slice for the given allocation.
    ///
    /// # Panics
    ///
    /// Panics if the allocation is out of bounds. This should never happen
    /// if you only use allocations returned by this allocator.
    #[inline]
    pub fn get(&self, alloc: FrameAllocation) -> &[u8] {
        &self.buffer[alloc.start..alloc.start + alloc.len]
    }

    /// Returns a mutable slice for the given allocation.
    ///
    /// # Panics
    ///
    /// Panics if the allocation is out of bounds.
    #[inline]
    pub fn get_mut(&mut self, alloc: FrameAllocation) -> &mut [u8] {
        &mut self.buffer[alloc.start..alloc.start + alloc.len]
    }

    /// Resets the allocator for the next frame.
    ///
    /// This is an O(1) operation that simply resets the offset. Memory is not
    /// zeroed or freed. Any existing [`FrameAllocation`] handles become invalid.
    #[inline]
    pub fn reset(&mut self) {
        self.offset = 0;
    }
}

// =============================================================================
// ObjectPool - Generational handle-based pool
// =============================================================================

/// Handle to an object in an [`ObjectPool`].
///
/// Includes a generation counter to detect stale handles. Attempting to access
/// a freed object with a stale handle returns `None` instead of corrupted data.
///
/// # Generational Safety
///
/// When an object is freed, its slot's generation is incremented. Any outstanding
/// handles to that slot will have an outdated generation and will fail validation.
/// This prevents the ABA problem where a freed slot is reallocated to a new object.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PoolHandle {
    index: u32,
    generation: u32,
}

impl PoolHandle {
    /// Returns the index of this handle within the pool.
    ///
    /// This is primarily useful for debugging.
    #[inline]
    pub const fn index(&self) -> u32 {
        self.index
    }

    /// Returns the generation of this handle.
    ///
    /// This is primarily useful for debugging.
    #[inline]
    pub const fn generation(&self) -> u32 {
        self.generation
    }
}

/// Internal slot in an object pool.
struct Slot<T> {
    value: Option<T>,
    generation: u32,
}

/// Object pool for reusable allocations with generational handles.
///
/// This pool maintains a fixed number of slots that can be allocated and freed.
/// Handles include a generation counter to detect use-after-free bugs: when an
/// object is freed, its generation is incremented, invalidating any outstanding
/// handles to that slot.
///
/// # Safety
///
/// This is 100% safe Rust with no `UnsafeCell` or raw pointers. The generational
/// handle system provides memory safety guarantees similar to `Rc<RefCell<T>>` but
/// with zero overhead for the common case.
///
/// # Example
///
/// ```
/// use lumina::memory::{ObjectPool, PoolHandle};
///
/// let mut pool: ObjectPool<String> = ObjectPool::with_capacity(10);
///
/// // Allocate some objects
/// let h1 = pool.alloc("hello".to_string()).unwrap();
/// let h2 = pool.alloc("world".to_string()).unwrap();
///
/// assert_eq!(pool.get(h1), Some(&"hello".to_string()));
/// assert_eq!(pool.get(h2), Some(&"world".to_string()));
///
/// // Free an object
/// pool.free(h1);
///
/// // The handle is now stale
/// assert_eq!(pool.get(h1), None);
/// assert!(!pool.is_valid(h1));
///
/// // But h2 is still valid
/// assert_eq!(pool.get(h2), Some(&"world".to_string()));
/// ```
pub struct ObjectPool<T> {
    slots: Vec<Slot<T>>,
    free_list: Vec<usize>,
}

impl<T> ObjectPool<T> {
    /// Creates a new object pool with the given capacity.
    ///
    /// All slots start empty and available for allocation.
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            slots: (0..capacity)
                .map(|_| Slot {
                    value: None,
                    generation: 0,
                })
                .collect(),
            free_list: (0..capacity).rev().collect(),
        }
    }

    /// Returns the total capacity of this pool.
    #[inline]
    pub fn capacity(&self) -> usize {
        self.slots.len()
    }

    /// Returns the number of currently allocated objects.
    #[inline]
    pub fn len(&self) -> usize {
        self.slots.len() - self.free_list.len()
    }

    /// Returns `true` if no objects are currently allocated.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.free_list.len() == self.slots.len()
    }

    /// Allocates an object, returning a handle.
    ///
    /// Returns `None` if the pool is full.
    pub fn alloc(&mut self, value: T) -> Option<PoolHandle> {
        let index = self.free_list.pop()?;
        let slot = &mut self.slots[index];
        slot.value = Some(value);
        Some(PoolHandle {
            index: index as u32,
            generation: slot.generation,
        })
    }

    /// Frees an object, invalidating its handle.
    ///
    /// After freeing, the generation is incremented so any outstanding handles
    /// to this slot will return `None` when accessed.
    ///
    /// If the handle is already stale (object was already freed), this is a no-op.
    pub fn free(&mut self, handle: PoolHandle) {
        if let Some(slot) = self.slots.get_mut(handle.index as usize)
            && slot.generation == handle.generation
            && slot.value.is_some()
        {
            slot.value = None;
            slot.generation = slot.generation.wrapping_add(1);
            self.free_list.push(handle.index as usize);
        }
    }

    /// Returns a reference to an object by handle.
    ///
    /// Returns `None` if the handle is stale (object was freed).
    #[inline]
    pub fn get(&self, handle: PoolHandle) -> Option<&T> {
        let slot = self.slots.get(handle.index as usize)?;
        if slot.generation == handle.generation {
            slot.value.as_ref()
        } else {
            None
        }
    }

    /// Returns a mutable reference to an object by handle.
    ///
    /// Returns `None` if the handle is stale (object was freed).
    #[inline]
    pub fn get_mut(&mut self, handle: PoolHandle) -> Option<&mut T> {
        let slot = self.slots.get_mut(handle.index as usize)?;
        if slot.generation == handle.generation {
            slot.value.as_mut()
        } else {
            None
        }
    }

    /// Checks if a handle is still valid.
    ///
    /// A handle is valid if it points to an allocated object with the correct generation.
    #[inline]
    pub fn is_valid(&self, handle: PoolHandle) -> bool {
        self.slots
            .get(handle.index as usize)
            .map(|slot| slot.generation == handle.generation && slot.value.is_some())
            .unwrap_or(false)
    }

    /// Clears all objects from the pool.
    ///
    /// All handles become invalid after this operation.
    pub fn clear(&mut self) {
        for slot in self.slots.iter_mut() {
            if slot.value.is_some() {
                slot.value = None;
                slot.generation = slot.generation.wrapping_add(1);
            }
        }
        // Rebuild free list (in reverse order for consistent allocation order)
        self.free_list = (0..self.slots.len()).rev().collect();
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod static_buffer_tests {
    use super::*;

    #[test]
    fn static_quad_buffer_new_is_const() {
        // Verify const fn works at compile time
        const BUFFER: StaticQuadBuffer<10> = StaticQuadBuffer::new();
        assert_eq!(BUFFER.len(), 0);
        assert_eq!(BUFFER.capacity(), 10);
    }

    #[test]
    fn static_quad_buffer_push_increments_count() {
        let mut buffer: StaticQuadBuffer<10> = StaticQuadBuffer::new();
        assert_eq!(buffer.len(), 0);

        buffer.push(QuadInstance::DEFAULT).unwrap();
        assert_eq!(buffer.len(), 1);
    }

    #[test]
    fn static_quad_buffer_push_fails_when_full() {
        let mut buffer: StaticQuadBuffer<2> = StaticQuadBuffer::new();
        buffer.push(QuadInstance::DEFAULT).unwrap();
        buffer.push(QuadInstance::DEFAULT).unwrap();

        let result = buffer.push(QuadInstance::DEFAULT);
        assert!(matches!(result, Err(BufferFullError)));
    }

    #[test]
    fn static_quad_buffer_clear_resets_count() {
        let mut buffer: StaticQuadBuffer<10> = StaticQuadBuffer::new();
        buffer.push(QuadInstance::DEFAULT).unwrap();
        buffer.push(QuadInstance::DEFAULT).unwrap();

        buffer.clear();
        assert_eq!(buffer.len(), 0);
    }

    #[test]
    fn static_quad_buffer_as_slice_returns_correct_length() {
        let mut buffer: StaticQuadBuffer<10> = StaticQuadBuffer::new();
        buffer.push(QuadInstance::DEFAULT).unwrap();
        buffer.push(QuadInstance::DEFAULT).unwrap();
        buffer.push(QuadInstance::DEFAULT).unwrap();

        assert_eq!(buffer.as_slice().len(), 3);
    }

    #[test]
    fn static_quad_buffer_zero_capacity() {
        let mut buffer: StaticQuadBuffer<0> = StaticQuadBuffer::new();
        let result = buffer.push(QuadInstance::DEFAULT);
        assert!(matches!(result, Err(BufferFullError)));
    }

    #[test]
    fn static_quad_buffer_large_capacity() {
        // Test with realistic UI size
        let mut buffer: StaticQuadBuffer<1000> = StaticQuadBuffer::new();
        for _ in 0..1000 {
            buffer.push(QuadInstance::DEFAULT).unwrap();
        }
        assert_eq!(buffer.as_slice().len(), 1000);
    }

    #[test]
    fn static_quad_buffer_get_returns_correct_element() {
        let mut buffer: StaticQuadBuffer<10> = StaticQuadBuffer::new();
        buffer
            .push(QuadInstance::DEFAULT.at(10.0, 20.0))
            .unwrap();
        buffer
            .push(QuadInstance::DEFAULT.at(30.0, 40.0))
            .unwrap();

        // position is now [x, y, z]
        assert_eq!(buffer.get(0).unwrap().position, [10.0, 20.0, 0.0]);
        assert_eq!(buffer.get(1).unwrap().position, [30.0, 40.0, 0.0]);
        assert!(buffer.get(2).is_none());
    }

    #[test]
    fn static_quad_buffer_get_mut_allows_modification() {
        let mut buffer: StaticQuadBuffer<10> = StaticQuadBuffer::new();
        buffer.push(QuadInstance::DEFAULT).unwrap();

        buffer.get_mut(0).unwrap().position = [100.0, 200.0, 0.0];
        assert_eq!(buffer.get(0).unwrap().position, [100.0, 200.0, 0.0]);
    }

    #[test]
    fn static_quad_buffer_is_full() {
        let mut buffer: StaticQuadBuffer<2> = StaticQuadBuffer::new();
        assert!(!buffer.is_full());

        buffer.push(QuadInstance::DEFAULT).unwrap();
        assert!(!buffer.is_full());

        buffer.push(QuadInstance::DEFAULT).unwrap();
        assert!(buffer.is_full());
    }

    #[test]
    fn static_quad_buffer_default_trait() {
        let buffer: StaticQuadBuffer<10> = StaticQuadBuffer::default();
        assert_eq!(buffer.len(), 0);
        assert_eq!(buffer.capacity(), 10);
    }
}

#[cfg(test)]
mod frame_allocator_tests {
    use super::*;

    #[test]
    fn frame_allocator_new_creates_with_capacity() {
        let alloc = FrameAllocator::new(1024);
        assert_eq!(alloc.used(), 0);
        assert_eq!(alloc.capacity(), 1024);
    }

    #[test]
    fn frame_allocator_alloc_returns_valid_handle() {
        let mut alloc = FrameAllocator::new(1024);
        let handle = alloc.alloc(64, 8);
        assert!(handle.is_some());
        assert_eq!(handle.unwrap().len(), 64);
    }

    #[test]
    fn frame_allocator_alloc_updates_used() {
        let mut alloc = FrameAllocator::new(1024);
        alloc.alloc(64, 8);
        assert!(alloc.used() >= 64);
    }

    #[test]
    fn frame_allocator_alloc_respects_alignment() {
        let mut alloc = FrameAllocator::new(1024);

        // Allocate 3 bytes, then request 8-byte aligned
        alloc.alloc(3, 1).unwrap();
        let handle = alloc.alloc(8, 8).unwrap();

        // The start offset should be aligned
        assert_eq!(handle.start() % 8, 0);
    }

    #[test]
    fn frame_allocator_alloc_returns_none_when_full() {
        let mut alloc = FrameAllocator::new(64);

        // Fill the allocator
        alloc.alloc(60, 1).unwrap();

        // Next allocation should fail
        let handle = alloc.alloc(16, 1);
        assert!(handle.is_none());
    }

    #[test]
    fn frame_allocator_reset_clears_used() {
        let mut alloc = FrameAllocator::new(1024);
        alloc.alloc(512, 8);
        assert!(alloc.used() > 0);

        alloc.reset();
        assert_eq!(alloc.used(), 0);
    }

    #[test]
    fn frame_allocator_reset_allows_reuse() {
        let mut alloc = FrameAllocator::new(64);

        // Fill it
        alloc.alloc(60, 1).unwrap();
        assert!(alloc.alloc(16, 1).is_none());

        // Reset and allocate again
        alloc.reset();
        assert!(alloc.alloc(60, 1).is_some());
    }

    #[test]
    fn frame_allocator_sequential_allocations_non_overlapping() {
        let mut alloc = FrameAllocator::new(1024);

        let h1 = alloc.alloc(32, 8).unwrap();
        let h2 = alloc.alloc(32, 8).unwrap();

        // Allocations should not overlap
        assert!(h1.start() + h1.len() <= h2.start() || h2.start() + h2.len() <= h1.start());
    }

    #[test]
    fn frame_allocator_get_returns_correct_slice() {
        let mut alloc = FrameAllocator::new(1024);
        let handle = alloc.alloc(4, 1).unwrap();

        // Write to the allocation
        let slice = alloc.get_mut(handle);
        slice.copy_from_slice(&[1, 2, 3, 4]);

        // Read back
        assert_eq!(alloc.get(handle), &[1, 2, 3, 4]);
    }

    #[test]
    fn frame_allocation_is_empty() {
        let mut alloc = FrameAllocator::new(1024);
        let zero = alloc.alloc(0, 1).unwrap();
        let non_zero = alloc.alloc(10, 1).unwrap();

        assert!(zero.is_empty());
        assert!(!non_zero.is_empty());
    }

    #[test]
    fn frame_allocator_remaining() {
        let mut alloc = FrameAllocator::new(100);
        assert_eq!(alloc.remaining(), 100);

        alloc.alloc(30, 1).unwrap();
        assert_eq!(alloc.remaining(), 70);

        alloc.reset();
        assert_eq!(alloc.remaining(), 100);
    }
}

#[cfg(test)]
mod object_pool_tests {
    use super::*;

    #[test]
    fn object_pool_with_capacity_starts_empty_but_available() {
        let pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        assert!(pool.is_empty());
        assert_eq!(pool.capacity(), 10);
    }

    #[test]
    fn object_pool_alloc_returns_handle() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        let handle = pool.alloc(42);
        assert!(handle.is_some());
    }

    #[test]
    fn object_pool_get_returns_allocated_value() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        let handle = pool.alloc(42).unwrap();

        assert_eq!(pool.get(handle), Some(&42));
    }

    #[test]
    fn object_pool_get_mut_allows_modification() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        let handle = pool.alloc(42).unwrap();

        *pool.get_mut(handle).unwrap() = 100;
        assert_eq!(pool.get(handle), Some(&100));
    }

    #[test]
    fn object_pool_free_makes_slot_available() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(1);
        let handle = pool.alloc(42).unwrap();

        // Pool is full
        assert!(pool.alloc(43).is_none());

        // Free and allocate again
        pool.free(handle);
        let new_handle = pool.alloc(44);
        assert!(new_handle.is_some());
    }

    #[test]
    fn object_pool_free_invalidates_handle() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        let handle = pool.alloc(42).unwrap();

        pool.free(handle);
        // Stale handle returns None due to generation mismatch
        assert_eq!(pool.get(handle), None);
        assert!(!pool.is_valid(handle));
    }

    #[test]
    fn object_pool_generational_handles_prevent_aba() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(1);

        // Allocate, free, reallocate
        let handle1 = pool.alloc(42).unwrap();
        pool.free(handle1);
        let handle2 = pool.alloc(99).unwrap();

        // handle1 is stale - same index but different generation
        assert_eq!(pool.get(handle1), None);
        assert_eq!(pool.get(handle2), Some(&99));

        // Handles should have same index but different generation
        assert_eq!(handle1.index(), handle2.index());
        assert_ne!(handle1.generation(), handle2.generation());
    }

    #[test]
    fn object_pool_alloc_returns_none_when_full() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(2);
        pool.alloc(1).unwrap();
        pool.alloc(2).unwrap();

        assert!(pool.alloc(3).is_none());
    }

    #[test]
    fn object_pool_handles_are_copy() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        let handle = pool.alloc(42).unwrap();

        let handle_copy = handle;
        assert_eq!(pool.get(handle), pool.get(handle_copy));
    }

    #[test]
    fn object_pool_handles_are_eq() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(10);
        let handle = pool.alloc(42).unwrap();
        let handle_copy = handle;

        assert_eq!(handle, handle_copy);
    }

    #[test]
    fn object_pool_is_valid_checks_generation() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(1);

        let handle = pool.alloc(42).unwrap();
        assert!(pool.is_valid(handle));

        pool.free(handle);
        assert!(!pool.is_valid(handle));

        let new_handle = pool.alloc(99).unwrap();
        assert!(pool.is_valid(new_handle));
        assert!(!pool.is_valid(handle)); // Still invalid
    }

    #[test]
    fn object_pool_multiple_alloc_free_cycles() {
        let mut pool: ObjectPool<String> = ObjectPool::with_capacity(3);

        // Cycle 1
        let h1 = pool.alloc("a".to_string()).unwrap();
        let h2 = pool.alloc("b".to_string()).unwrap();
        pool.free(h1);

        // Cycle 2 - h1's slot should be reused but with new generation
        let h3 = pool.alloc("c".to_string()).unwrap();
        assert!(pool.get(h3).is_some());
        assert!(pool.get(h1).is_none()); // h1 is stale

        pool.free(h2);
        pool.free(h3);

        // All slots available again
        assert!(pool.alloc("d".to_string()).is_some());
        assert!(pool.alloc("e".to_string()).is_some());
        assert!(pool.alloc("f".to_string()).is_some());
    }

    #[test]
    fn object_pool_free_is_idempotent_for_stale_handles() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(1);

        let handle = pool.alloc(42).unwrap();
        pool.free(handle);

        // Freeing again with stale handle does nothing
        pool.free(handle);

        // Pool should still have one free slot
        assert!(pool.alloc(99).is_some());
    }

    #[test]
    fn object_pool_generation_wraps() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(1);

        // This would take forever to actually test wrapping at u32::MAX,
        // but we verify the wrapping_add behavior is used
        let handle = pool.alloc(1).unwrap();
        let initial_gen = handle.generation();

        pool.free(handle);
        let handle2 = pool.alloc(2).unwrap();

        assert_eq!(handle2.generation(), initial_gen.wrapping_add(1));
    }

    #[test]
    fn object_pool_len_tracks_allocations() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(5);

        assert_eq!(pool.len(), 0);

        let h1 = pool.alloc(1).unwrap();
        assert_eq!(pool.len(), 1);

        let h2 = pool.alloc(2).unwrap();
        assert_eq!(pool.len(), 2);

        pool.free(h1);
        assert_eq!(pool.len(), 1);

        pool.free(h2);
        assert_eq!(pool.len(), 0);
    }

    #[test]
    fn object_pool_clear_invalidates_all_handles() {
        let mut pool: ObjectPool<u32> = ObjectPool::with_capacity(5);

        let h1 = pool.alloc(1).unwrap();
        let h2 = pool.alloc(2).unwrap();
        let h3 = pool.alloc(3).unwrap();

        pool.clear();

        assert!(!pool.is_valid(h1));
        assert!(!pool.is_valid(h2));
        assert!(!pool.is_valid(h3));
        assert!(pool.is_empty());
    }
}
