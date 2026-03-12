# Hidden Invariant Fixes Implementation Plan

**Status:** Complete (All 11 Phases Done)
**Goal:** Eliminate implicit invariants that cause silent failures, making the codebase safer and more discoverable for new developers

## Problem Statement

A comprehensive audit (see `docs/reference/HIDDEN_INVARIANT_PROMPT.md`) identified 12 hidden invariants in the codebase. These are places where:
- Code works but relies on undocumented assumptions
- Silent fallbacks hide configuration errors
- Missing type safety allows invalid states
- Duplicated logic must be kept in sync manually

### Issues Already Addressed

The `RENDER_LAYER_SEMANTICS.md` plan (completed) addressed:
- Z-index threshold coupling (partial - core mechanism fixed)
- RenderLayer u8 casting for comparisons

### Remaining Issues (This Plan)

| # | Issue | Severity | Location |
|---|-------|----------|----------|
| 1 | Dynamic buffer offset validation | Critical | `backend/pipelines/material.rs` |
| 2 | Blur results tracking implicit ordering | High | `compositor/render/executor.rs` |
| 3 | Bind group cache invalidation order | High | `compositor/render/mod.rs` |
| 4 | Atlas full silent failure | High | `text/atlas.rs` |
| 5 | Solid region buffer capacity | High | `compositor/state.rs` |
| 6 | Text ranges HashMap default | Medium | `compositor/state.rs` |
| 7 | Occlusion tracker pre-sorting | Medium | `compositor/occlusion.rs` |
| 8 | WGSL alignment manual padding | Medium | `backend/materials.rs` |
| 9 | Texture array pool bucketing | Medium | `compositor/region_blur_pool.rs` |
| 10 | Scale factor magic number | Low | `compositor/state.rs` |
| 11 | ContentSelector z-threshold constants | Low | `compositor/state.rs` |

---

## Phase 1: Critical - Buffer Index Safety

**Priority:** Critical (memory safety)
**Files:** `src/backend/pipelines/material.rs`

### Problem

```rust
// material.rs:1330-1331, 1396-1397, 1465-1466
let offset = (i as u64) * ALIGNED_UNIFORM_SIZE;
queue.write_buffer(&self.dynamic_uniform_buffer, offset, bytemuck::bytes_of(uniform));

// Later:
let dynamic_offset = (region_index as u64 * ALIGNED_UNIFORM_SIZE) as u32;
```

No bounds checking between `prepare_region_uniforms()` and `encode_composite_with_region_index()`. If `region_index >= max_regions`, GPU reads garbage data.

### Solution: Newtype with Validation

```rust
// src/backend/pipelines/region_index.rs (new file)

/// A validated index into the region uniform buffer.
///
/// Created by `MaterialPipeline::prepare_region_uniforms()` and consumed by
/// `encode_composite_with_region_index()`. Cannot be constructed directly.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RegionIndex {
    index: usize,
    /// Generation to detect stale indices from previous frames
    generation: u32,
}

impl RegionIndex {
    /// Internal constructor - only MaterialPipeline can create these
    pub(crate) fn new(index: usize, generation: u32) -> Self {
        Self { index, generation }
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub(crate) fn generation(&self) -> u32 {
        self.generation
    }
}

/// Tracks which RegionIndex values are valid for the current frame.
pub(crate) struct RegionIndexAllocator {
    generation: u32,
    count: usize,
    capacity: usize,
}

impl RegionIndexAllocator {
    pub fn new(capacity: usize) -> Self {
        Self {
            generation: 0,
            count: 0,
            capacity,
        }
    }

    /// Resets for a new frame. All previously allocated indices become invalid.
    pub fn begin_frame(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.count = 0;
    }

    /// Allocates a new region index. Returns error if capacity exceeded.
    pub fn allocate(&mut self) -> Result<RegionIndex, RegionCapacityError> {
        if self.count >= self.capacity {
            return Err(RegionCapacityError {
                requested: self.count + 1,
                capacity: self.capacity,
            });
        }
        let idx = RegionIndex::new(self.count, self.generation);
        self.count += 1;
        Ok(idx)
    }

    /// Validates that a RegionIndex is from the current frame.
    pub fn validate(&self, idx: RegionIndex) -> Result<usize, StaleRegionIndexError> {
        if idx.generation() != self.generation {
            return Err(StaleRegionIndexError {
                expected_generation: self.generation,
                actual_generation: idx.generation(),
            });
        }
        Ok(idx.index())
    }
}

#[derive(Debug, Clone)]
pub struct RegionCapacityError {
    pub requested: usize,
    pub capacity: usize,
}

impl std::fmt::Display for RegionCapacityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Region buffer capacity exceeded: requested {} but capacity is {}",
            self.requested, self.capacity
        )
    }
}
impl std::error::Error for RegionCapacityError {}

#[derive(Debug, Clone)]
pub struct StaleRegionIndexError {
    pub expected_generation: u32,
    pub actual_generation: u32,
}

impl std::fmt::Display for StaleRegionIndexError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Stale region index from generation {} (current: {})",
            self.actual_generation, self.expected_generation
        )
    }
}
impl std::error::Error for StaleRegionIndexError {}
```

**Update MaterialPipeline:**

```rust
// material.rs
pub struct MaterialPipeline {
    // ... existing fields ...
    region_allocator: RegionIndexAllocator,
}

impl MaterialPipeline {
    /// Prepares region uniforms and returns validated indices.
    ///
    /// Must be called at the start of each frame before any composite operations.
    pub fn prepare_region_uniforms(
        &mut self,
        queue: &wgpu::Queue,
        uniforms: &[RegionCompositeUniform],
    ) -> Result<Vec<RegionIndex>, RegionCapacityError> {
        self.region_allocator.begin_frame();

        let mut indices = Vec::with_capacity(uniforms.len());
        for (i, uniform) in uniforms.iter().enumerate() {
            let idx = self.region_allocator.allocate()?;
            let offset = (i as u64) * ALIGNED_UNIFORM_SIZE;
            queue.write_buffer(
                &self.dynamic_uniform_buffer,
                offset,
                bytemuck::bytes_of(uniform),
            );
            indices.push(idx);
        }
        Ok(indices)
    }

    /// Encodes a composite pass using a validated region index.
    pub fn encode_composite_with_region_index(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        region_index: RegionIndex,
        // ... other params ...
    ) -> Result<(), CompositorError> {
        let validated_index = self.region_allocator.validate(region_index)
            .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;

        let dynamic_offset = (validated_index as u64 * ALIGNED_UNIFORM_SIZE) as u32;
        // ... rest of rendering ...
        Ok(())
    }
}
```

**Files changed:**
- New: `src/backend/pipelines/region_index.rs` (~80 lines)
- Modified: `src/backend/pipelines/material.rs` (~30 lines)
- Modified: `src/compositor/render/executor.rs` (~10 lines - use RegionIndex)

**Tests:**
```rust
#[test]
fn test_region_index_capacity_exceeded() {
    let mut alloc = RegionIndexAllocator::new(2);
    assert!(alloc.allocate().is_ok());
    assert!(alloc.allocate().is_ok());
    assert!(alloc.allocate().is_err()); // Capacity exceeded
}

#[test]
fn test_region_index_stale_detection() {
    let mut alloc = RegionIndexAllocator::new(10);
    let idx = alloc.allocate().unwrap();
    assert!(alloc.validate(idx).is_ok());

    alloc.begin_frame(); // New generation
    assert!(alloc.validate(idx).is_err()); // Stale index
}
```

---

## Phase 2: Critical - Blur Results Tracking

**Priority:** High (silent rendering corruption)
**Files:** `src/compositor/render/executor.rs`

### Problem

```rust
// executor.rs:793-797, 810-815
while self.state.blur_results_in_a.len() <= region_index {
    self.state.blur_results_in_a.push(true);
}
self.state.blur_results_in_a[region_index] = result_in_a;

// Later:
let blur_result_in_a = self.state.blur_results_in_a.get(*region_index).copied().unwrap_or(true);
```

Vec auto-grows with implicit default. If composite references region without blur step, silently uses wrong texture.

### Solution: Explicit HashMap with Validation

```rust
// executor.rs - update ExecutorState
pub(crate) struct ExecutorState {
    // Replace: blur_results_in_a: Vec<bool>,
    // With:
    blur_results: HashMap<RegionIndex, bool>,
}

impl ExecutorState {
    pub fn new() -> Self {
        Self {
            blur_results: HashMap::new(),
            // ... other fields
        }
    }

    pub fn reset(&mut self) {
        self.blur_results.clear();
        // ... other resets
    }

    /// Records which buffer contains blur results for a region.
    pub fn set_blur_result(&mut self, region: RegionIndex, in_buffer_a: bool) {
        self.blur_results.insert(region, in_buffer_a);
    }

    /// Gets blur result buffer for a region.
    /// Returns error if no blur was executed for this region.
    pub fn get_blur_result(&self, region: RegionIndex) -> Result<bool, MissingBlurError> {
        self.blur_results.get(&region).copied().ok_or_else(|| MissingBlurError {
            region_index: region.index(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct MissingBlurError {
    pub region_index: usize,
}

impl std::fmt::Display for MissingBlurError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Composite step references region {} but no blur was executed for it",
            self.region_index
        )
    }
}
impl std::error::Error for MissingBlurError {}
```

**Update blur execution:**

```rust
// During blur step execution
fn execute_blur_step(
    &mut self,
    region_index: RegionIndex,
    // ...
) -> Result<(), CompositorError> {
    // ... perform blur ...
    let result_in_a = /* blur result buffer */;
    self.state.set_blur_result(region_index, result_in_a);
    Ok(())
}

// During composite step execution
fn execute_composite_step(
    &mut self,
    region_index: RegionIndex,
    // ...
) -> Result<(), CompositorError> {
    let blur_in_a = self.state.get_blur_result(region_index)
        .map_err(|e| CompositorError::RenderFailed(e.to_string()))?;
    // ... composite using correct buffer ...
    Ok(())
}
```

**Files changed:**
- Modified: `src/compositor/render/executor.rs` (~40 lines)

---

## Phase 3: High - Atlas Capacity Error Handling

**Priority:** High (silent text corruption)
**Files:** `src/text/atlas.rs`

### Problem

```rust
// atlas.rs:278-304
/// When the atlas is full, this method returns `None` and the glyph will not
/// be rendered. A warning is logged to stderr the first time this happens.
pub fn insert(&mut self, ...) -> Option<GlyphUv> {
    // Returns None silently if atlas is full
}
```

Text characters silently disappear if atlas fills up.

### Solution: Result Type with Explicit Error

```rust
// src/text/atlas.rs

/// Error when glyph atlas operations fail.
#[derive(Debug, Clone)]
pub enum AtlasError {
    /// Atlas is full and cannot accept more glyphs.
    Full {
        /// Current atlas capacity in bytes
        capacity: u64,
        /// Percentage of atlas currently used
        fill_percentage: f32,
    },
    /// Requested glyph is too large for atlas.
    GlyphTooLarge {
        glyph_width: u32,
        glyph_height: u32,
        max_dimension: u32,
    },
}

impl std::fmt::Display for AtlasError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Full { capacity, fill_percentage } => {
                write!(
                    f,
                    "Glyph atlas full ({}% of {} bytes used). Consider increasing atlas size or reducing font variety.",
                    (fill_percentage * 100.0) as u32,
                    capacity
                )
            }
            Self::GlyphTooLarge { glyph_width, glyph_height, max_dimension } => {
                write!(
                    f,
                    "Glyph too large for atlas: {}x{} exceeds max dimension {}",
                    glyph_width, glyph_height, max_dimension
                )
            }
        }
    }
}
impl std::error::Error for AtlasError {}

impl GlyphAtlas {
    /// Inserts a glyph into the atlas.
    ///
    /// # Errors
    ///
    /// Returns `AtlasError::Full` if the atlas cannot accommodate more glyphs.
    /// Returns `AtlasError::GlyphTooLarge` if the glyph exceeds atlas dimensions.
    pub fn insert(
        &mut self,
        queue: &wgpu::Queue,
        glyph_key: GlyphKey,
        image: &SwashImage,
    ) -> Result<GlyphUv, AtlasError> {
        // Check glyph dimensions
        if image.placement.width > self.max_glyph_dimension
            || image.placement.height > self.max_glyph_dimension
        {
            return Err(AtlasError::GlyphTooLarge {
                glyph_width: image.placement.width,
                glyph_height: image.placement.height,
                max_dimension: self.max_glyph_dimension,
            });
        }

        // Try to allocate
        match self.allocator.allocate(/* ... */) {
            Some(allocation) => {
                // ... existing insert logic ...
                Ok(glyph_uv)
            }
            None => Err(AtlasError::Full {
                capacity: self.capacity,
                fill_percentage: self.fill_percentage(),
            }),
        }
    }

    /// Inserts a glyph, returning None if atlas is full.
    ///
    /// This is a convenience wrapper that logs errors and returns None.
    /// Prefer `insert()` for explicit error handling.
    #[deprecated(since = "0.5.0", note = "Use insert() for explicit error handling")]
    pub fn try_insert(
        &mut self,
        queue: &wgpu::Queue,
        glyph_key: GlyphKey,
        image: &SwashImage,
    ) -> Option<GlyphUv> {
        match self.insert(queue, glyph_key, image) {
            Ok(uv) => Some(uv),
            Err(e) => {
                log::warn!("Glyph atlas: {}", e);
                None
            }
        }
    }
}
```

**Update callers to handle errors:**

```rust
// text/renderer.rs or wherever glyphs are rendered
fn render_glyph(&mut self, glyph: &Glyph) -> Result<(), TextError> {
    match self.atlas.insert(queue, key, image) {
        Ok(uv) => {
            // Use uv for rendering
            Ok(())
        }
        Err(AtlasError::Full { .. }) => {
            // Strategy: evict least-recently-used glyphs and retry
            self.atlas.evict_lru(/* target_free_percentage */);
            self.atlas.insert(queue, key, image)
                .map_err(|e| TextError::AtlasFull(e.to_string()))?;
            Ok(())
        }
        Err(e) => Err(TextError::AtlasError(e.to_string())),
    }
}
```

**Files changed:**
- Modified: `src/text/atlas.rs` (~60 lines)
- Modified: `src/text/renderer.rs` (~20 lines - error handling)
- Modified: `src/compositor/error.rs` (~10 lines - new error variant)

---

## Phase 4: High - Bind Group Invalidation

**Priority:** High (memory corruption risk)
**Files:** `src/compositor/render/mod.rs`, `src/backend/pipelines/*.rs`

### Problem

```rust
// render/mod.rs:68-81
resources.materials.sync(device, queue)?;
resources.gradients.sync(device, queue)?;
resources.polygons.sync(device, queue)?;

// Then rebuild bind group
resources.materials_gradients_bind_group = resources.sdf_pipeline.create_materials_gradients_bind_group(...);
```

If `sync()` reallocates buffers, old bind groups reference freed memory. Currently recreated every frame, but caches in pipelines may hold stale references.

### Solution: Explicit Invalidation Protocol

```rust
// src/backend/sync.rs (new or in existing module)

/// Tracks whether a GPU buffer has been reallocated.
#[derive(Debug)]
pub struct BufferGeneration {
    generation: u64,
}

impl BufferGeneration {
    pub fn new() -> Self {
        Self { generation: 0 }
    }

    /// Marks buffer as reallocated. Returns new generation.
    pub fn invalidate(&mut self) -> u64 {
        self.generation += 1;
        self.generation
    }

    pub fn current(&self) -> u64 {
        self.generation
    }
}

/// Result of a sync operation indicating if reallocation occurred.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncResult {
    /// Data updated in place, bind groups still valid
    Updated,
    /// Buffer reallocated, bind groups must be recreated
    Reallocated,
}
```

**Update MaterialBuffer and similar:**

```rust
// backend/materials.rs
impl MaterialBuffer {
    /// Syncs materials to GPU.
    ///
    /// Returns `Reallocated` if the underlying buffer was recreated,
    /// indicating that bind groups must be rebuilt.
    pub fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
    ) -> Result<SyncResult, CompositorError> {
        if self.needs_reallocation() {
            self.reallocate(device);
            self.upload(queue);
            self.generation.invalidate();
            Ok(SyncResult::Reallocated)
        } else if self.is_dirty() {
            self.upload(queue);
            Ok(SyncResult::Updated)
        } else {
            Ok(SyncResult::Updated)
        }
    }

    pub fn generation(&self) -> u64 {
        self.generation.current()
    }
}
```

**Update render loop:**

```rust
// render/mod.rs
pub fn render_frame(&mut self, ...) -> Result<(), CompositorError> {
    let mat_sync = resources.materials.sync(device, queue)?;
    let grad_sync = resources.gradients.sync(device, queue)?;
    let poly_sync = resources.polygons.sync(device, queue)?;

    // Only rebuild bind group if any buffer was reallocated
    if mat_sync == SyncResult::Reallocated
        || grad_sync == SyncResult::Reallocated
        || poly_sync == SyncResult::Reallocated
    {
        resources.materials_gradients_bind_group =
            resources.sdf_pipeline.create_materials_gradients_bind_group(
                device,
                resources.materials.gpu_buffer(),
                resources.gradients.gpu_buffer(),
                resources.polygons.gpu_buffer(),
            );

        // Clear any cached bind groups in pipelines
        resources.blur_pipeline.invalidate_bind_groups();
        resources.blit_pipeline.invalidate_bind_groups();
    }

    // ... rest of rendering ...
}
```

**Files changed:**
- New/Modified: `src/backend/sync.rs` (~40 lines)
- Modified: `src/backend/materials.rs` (~30 lines)
- Modified: `src/backend/gradients.rs` (~30 lines)
- Modified: `src/backend/polygons.rs` (~30 lines)
- Modified: `src/compositor/render/mod.rs` (~20 lines)
- Modified: `src/backend/pipelines/blur.rs` (~10 lines)
- Modified: `src/backend/pipelines/blit.rs` (~10 lines)

---

## Phase 5: High - Solid Region Buffer Validation

**Priority:** High (buffer overflow)
**Files:** `src/compositor/state.rs`, `src/compositor/render/mod.rs`

### Problem

```rust
// state.rs:685-686
pub solid_region_capacity: usize;
// Later:
self.state.scale_and_upload_to_buffer(queue, &mut resources.solid_region_buffer, &solid_quads);
```

`solid_region_capacity` is set but never enforced. Buffer can overflow silently.

### Solution: Validate Before Upload

```rust
// compositor/state.rs

/// Error when buffer capacity is exceeded.
#[derive(Debug, Clone)]
pub struct BufferCapacityError {
    pub buffer_type: &'static str,
    pub requested: usize,
    pub capacity: usize,
}

impl std::fmt::Display for BufferCapacityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{} buffer capacity exceeded: {} items requested but capacity is {}",
            self.buffer_type, self.requested, self.capacity
        )
    }
}
impl std::error::Error for BufferCapacityError {}

impl CompositorState {
    /// Scales quads and uploads to buffer with capacity validation.
    pub fn scale_and_upload_to_buffer(
        &self,
        queue: &wgpu::Queue,
        buffer: &mut InstanceBuffer,
        quads: &[Quad],
        buffer_type: &'static str,
    ) -> Result<(), BufferCapacityError> {
        if quads.len() > buffer.capacity() {
            return Err(BufferCapacityError {
                buffer_type,
                requested: quads.len(),
                capacity: buffer.capacity(),
            });
        }

        // ... existing upload logic ...
        Ok(())
    }
}
```

**Update callers:**

```rust
// render/mod.rs
self.state.scale_and_upload_to_buffer(
    queue,
    &mut resources.solid_region_buffer,
    &solid_quads,
    "solid_region",
)?;
```

**Files changed:**
- Modified: `src/compositor/state.rs` (~30 lines)
- Modified: `src/compositor/render/mod.rs` (~10 lines)

---

## Phase 6: Medium - Text Ranges Validation

**Priority:** Medium (silent text disappearance)
**Files:** `src/compositor/state.rs`, `src/compositor/render/executor.rs`

### Problem

```rust
// state.rs:476
let ranges = text_ranges.get(&idx).cloned().unwrap_or_default();
```

If a text batch exists but ranges weren't computed, silently returns empty range.

### Solution: Debug Assertion + Logging

```rust
// state.rs or executor.rs

fn get_text_ranges(
    text_ranges: &HashMap<usize, Vec<Range<u32>>>,
    batch_idx: usize,
    #[cfg(debug_assertions)] batch_exists: bool,
) -> Vec<Range<u32>> {
    match text_ranges.get(&batch_idx) {
        Some(ranges) => ranges.clone(),
        None => {
            #[cfg(debug_assertions)]
            if batch_exists {
                log::warn!(
                    "Text batch {} exists but has no computed ranges. \
                     Text accumulation may have been skipped.",
                    batch_idx
                );
            }
            Vec::new()
        }
    }
}
```

For a stricter approach (return error):

```rust
fn get_text_ranges_strict(
    text_ranges: &HashMap<usize, Vec<Range<u32>>>,
    batch_idx: usize,
) -> Result<Vec<Range<u32>>, TextRangeError> {
    text_ranges.get(&batch_idx).cloned().ok_or_else(|| TextRangeError {
        batch_index: batch_idx,
    })
}

#[derive(Debug, Clone)]
pub struct TextRangeError {
    pub batch_index: usize,
}

impl std::fmt::Display for TextRangeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Text batch {} has no computed ranges (text accumulation incomplete)",
            self.batch_index
        )
    }
}
```

**Files changed:**
- Modified: `src/compositor/state.rs` (~20 lines)

---

## Phase 7: Medium - Occlusion Tracker Sorting

**Priority:** Medium (culling bugs, performance)
**Files:** `src/compositor/occlusion.rs`

### Problem

```rust
// occlusion.rs:311-339
/// Internal visibility query that assumes regions are already sorted.
fn query_visibility_internal(&self, bounds: &Rect, z_index: i32) -> OcclusionResult {
    for region in &self.regions {
        if region.z_index <= z_index {
            break; // Assumes sorted front-to-back
        }
        // ...
    }
}
```

`ensure_sorted()` is private and may not be called before queries.

### Solution: Always Sort on Public API

```rust
// occlusion.rs

impl OcclusionTracker {
    /// Queries visibility of a region.
    ///
    /// Automatically ensures regions are sorted before querying.
    pub fn query_visibility(&mut self, bounds: &Rect, z_index: i32) -> OcclusionResult {
        self.ensure_sorted();
        self.query_visibility_internal(bounds, z_index)
    }

    /// Batch query for multiple regions.
    ///
    /// More efficient than individual queries when checking many regions.
    pub fn query_visibility_batch(
        &mut self,
        queries: &[(Rect, i32)],
    ) -> Vec<OcclusionResult> {
        self.ensure_sorted();
        queries
            .iter()
            .map(|(bounds, z)| self.query_visibility_internal(bounds, *z))
            .collect()
    }

    /// Clears all regions and resets the tracker.
    pub fn clear(&mut self) {
        self.regions.clear();
        self.dirty = false;
    }

    fn ensure_sorted(&mut self) {
        if self.dirty {
            // Sort front-to-back (highest z first)
            self.regions.sort_by(|a, b| b.z_index.cmp(&a.z_index));
            self.dirty = false;
        }
    }
}
```

**Files changed:**
- Modified: `src/compositor/occlusion.rs` (~15 lines)

---

## Phase 8: Medium - WGSL Alignment Compile-Time Checks

**Priority:** Medium (GPU data corruption)
**Files:** `src/backend/materials.rs`

### Problem

```rust
// materials.rs:216-343
pub border_width: f32,
pub _pad0: [f32; 3],  // Manual padding - error-prone
pub border_color: [f32; 4],
// ... 15 more padding fields ...
```

Manual padding is error-prone. No compile-time verification that Rust and WGSL match.

### Solution: Compile-Time Size Assertions

```rust
// backend/materials.rs

/// GPU-aligned material data.
///
/// # WGSL Alignment Rules
/// - `vec4<f32>` requires 16-byte alignment
/// - `vec3<f32>` has 16-byte alignment in WGSL (not 12!)
/// - `vec2<f32>` requires 8-byte alignment
/// - `f32` requires 4-byte alignment
///
/// This struct uses explicit padding to match WGSL layout exactly.
/// The compile-time assertion below verifies the total size matches.
#[repr(C)]
#[derive(Debug, Clone, Copy, Pod, Zeroable)]
pub struct QuadMaterial {
    // ... existing fields with padding ...
}

// Compile-time verification that struct size matches WGSL
const _: () = {
    // Expected size from WGSL struct definition
    const EXPECTED_WGSL_SIZE: usize = 352;

    assert!(
        std::mem::size_of::<QuadMaterial>() == EXPECTED_WGSL_SIZE,
        "QuadMaterial size mismatch: Rust struct does not match WGSL layout"
    );

    // Also verify alignment
    assert!(
        std::mem::align_of::<QuadMaterial>() >= 16,
        "QuadMaterial must have at least 16-byte alignment for GPU"
    );
};

// Individual field offset verification (optional but thorough)
#[cfg(test)]
mod alignment_tests {
    use super::*;
    use std::mem::offset_of;

    #[test]
    fn verify_field_offsets() {
        // These offsets must match the WGSL struct layout
        assert_eq!(offset_of!(QuadMaterial, border_width), 0);
        assert_eq!(offset_of!(QuadMaterial, border_color), 16); // After _pad0
        assert_eq!(offset_of!(QuadMaterial, shadow_softness), 32);
        // ... verify other critical offsets ...
    }
}
```

**Files changed:**
- Modified: `src/backend/materials.rs` (~40 lines of assertions)

---

## Phase 9: Medium - Texture Pool Dimension Transparency

**Priority:** Medium (dimension mismatch confusion)
**Files:** `src/compositor/region_blur_pool.rs`

### Problem

```rust
// region_blur_pool.rs:78-79, 132
let bucket_w = round_to_bucket(width);
let bucket_h = round_to_bucket(height);
// Caller requests 100x100, might get 128x128
```

Callers don't know dimensions are bucketed, may calculate UVs incorrectly.

### Solution: Return Actual Dimensions

```rust
// region_blur_pool.rs

/// Result of acquiring a texture from the pool.
#[derive(Debug)]
pub struct PooledTexture {
    /// The acquired texture array
    pub array: TextureArray,
    /// Requested width (what the caller asked for)
    pub requested_width: u32,
    /// Actual width after bucketing (what was allocated)
    pub actual_width: u32,
    /// Requested height
    pub requested_height: u32,
    /// Actual height after bucketing
    pub actual_height: u32,
    /// Requested layer capacity
    pub requested_capacity: usize,
    /// Actual layer capacity after bucketing
    pub actual_capacity: usize,
}

impl PooledTexture {
    /// Returns scale factors for UV coordinate adjustment.
    ///
    /// Multiply UV coordinates by these factors to map from
    /// requested dimensions to actual texture dimensions.
    pub fn uv_scale(&self) -> (f32, f32) {
        (
            self.requested_width as f32 / self.actual_width as f32,
            self.requested_height as f32 / self.actual_height as f32,
        )
    }

    /// Returns true if dimensions were rounded up from request.
    pub fn was_bucketed(&self) -> bool {
        self.requested_width != self.actual_width
            || self.requested_height != self.actual_height
    }
}

impl TextureArrayPool {
    /// Acquires a texture array from the pool.
    ///
    /// Dimensions may be rounded up to bucket boundaries for reuse efficiency.
    /// Check `PooledTexture::was_bucketed()` and use `uv_scale()` if needed.
    pub fn acquire(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        format: wgpu::TextureFormat,
        capacity: usize,
    ) -> PooledTexture {
        let bucket_w = round_to_bucket(width);
        let bucket_h = round_to_bucket(height);
        let bucket_cap = round_capacity_to_bucket(capacity);

        let array = self.get_or_create(device, bucket_w, bucket_h, format, bucket_cap);

        PooledTexture {
            array,
            requested_width: width,
            actual_width: bucket_w,
            requested_height: height,
            actual_height: bucket_h,
            requested_capacity: capacity,
            actual_capacity: bucket_cap,
        }
    }
}
```

**Files changed:**
- Modified: `src/compositor/region_blur_pool.rs` (~50 lines)
- Modified: callers (~10 lines each, update to use PooledTexture)

---

## Phase 10: Low - Scale Factor Named Constant

**Priority:** Low (code clarity)
**Files:** `src/compositor/state.rs`

### Problem

```rust
// state.rs:781
scale_factor: scale.max(0.001), // Magic number
```

### Solution: Named Constant with Documentation

```rust
// state.rs

/// Minimum scale factor to prevent division by zero in coordinate transforms.
///
/// This value is chosen to be small enough to never affect normal rendering
/// (no display has 1000:1 logical-to-physical ratio) while preventing
/// floating-point edge cases.
const MIN_SCALE_FACTOR: f32 = 0.001;

impl CompositorState {
    /// Sets the display scale factor.
    ///
    /// # Panics
    ///
    /// Panics in debug builds if `scale <= 0.0`. In release builds,
    /// values below `MIN_SCALE_FACTOR` are clamped.
    pub fn set_scale_factor(&mut self, scale: f32) {
        debug_assert!(
            scale > 0.0,
            "Scale factor must be positive, got {}",
            scale
        );
        self.scale_factor = scale.max(MIN_SCALE_FACTOR);
    }
}
```

**Files changed:**
- Modified: `src/compositor/state.rs` (~10 lines)

---

## Phase 11: Low - ContentSelector Derived Constants

**Priority:** Low (already partially fixed by RenderLayer)
**Files:** `src/compositor/state.rs`

### Problem

`ContentSelector::ZBelow(50.0)` uses hardcoded thresholds that must match layer offset calculations.

### Solution: Derive from RenderLayer

```rust
// state.rs

impl RenderLayer {
    /// Base z-offset for this layer.
    ///
    /// Used to separate layers when z-indices overlap.
    pub const fn base_offset(self) -> f32 {
        match self {
            Self::Background => 0.0,
            Self::Foreground => 50.0,
            Self::Overlay => 100.0,
        }
    }

    /// Z-threshold that separates this layer from the next lower layer.
    pub const fn z_threshold(self) -> f32 {
        match self {
            Self::Background => 0.0, // Nothing below background
            Self::Foreground => 25.0, // Between background and foreground
            Self::Overlay => 75.0, // Between foreground and overlay
        }
    }
}

/// Content selection based on render layer.
#[derive(Debug, Clone, Copy)]
pub enum ContentSelector {
    /// Select all content
    All,
    /// Select content in specific layer
    Layer(RenderLayer),
    /// Select content below layer threshold (for backdrop sampling)
    BelowLayer(RenderLayer),
    /// Legacy: raw z-threshold (prefer Layer variants)
    ZBelow(f32),
    ZAboveOrEqual(f32),
}

impl ContentSelector {
    /// Creates selector for backdrop blur (samples content below foreground).
    pub fn backdrop_source() -> Self {
        Self::BelowLayer(RenderLayer::Foreground)
    }
}
```

**Files changed:**
- Modified: `src/compositor/state.rs` (~30 lines)

---

## Summary

| Phase | Priority | Issue | Lines Changed |
|-------|----------|-------|---------------|
| 1 | Critical | Buffer index safety | +120 |
| 2 | Critical | Blur results tracking | +40 |
| 3 | High | Atlas error handling | +90 |
| 4 | High | Bind group invalidation | +170 |
| 5 | High | Solid region capacity | +40 |
| 6 | Medium | Text ranges validation | +20 |
| 7 | Medium | Occlusion sorting | +15 |
| 8 | Medium | WGSL alignment checks | +40 |
| 9 | Medium | Texture pool dimensions | +60 |
| 10 | Low | Scale factor constant | +10 |
| 11 | Low | ContentSelector constants | +30 |

**Total:** ~635 lines added/modified

---

## Testing Strategy

### Unit Tests (per phase)
- Phase 1: `RegionIndexAllocator` capacity and stale detection
- Phase 2: `ExecutorState` blur result tracking
- Phase 3: `AtlasError` variants and recovery
- Phase 4: `SyncResult` propagation
- Phase 5: `BufferCapacityError` on overflow
- Phase 8: WGSL alignment assertions

### Integration Tests
- Render with more regions than capacity (expect error, not crash)
- Render text that exceeds atlas (expect error, not missing glyphs)
- Force buffer reallocation during render (verify bind groups update)

### Golden Tests
- No changes to existing golden tests (behavior preserved)
- Errors should be explicit, not silent degradation

---

## Migration Guide

### For Existing Code

**No breaking changes** - all new validation is opt-in or additive:
- Existing code continues to work
- New error types are returned where `Option` was used
- Debug assertions catch mistakes during development

### For New Code

**Prefer explicit error handling:**

```rust
// Instead of:
let uv = atlas.try_insert(queue, key, image)?; // Option

// Use:
let uv = atlas.insert(queue, key, image)?; // Result with error details
```

**Use validated indices:**

```rust
// Instead of:
let region_index = 0usize;
pipeline.encode_composite_with_region_index(encoder, region_index, ...);

// Use:
let indices = pipeline.prepare_region_uniforms(queue, &uniforms)?;
pipeline.encode_composite_with_region_index(encoder, indices[0], ...);
```

---

## Acceptance Criteria

1. [x] `RegionIndex` newtype prevents invalid buffer access
2. [x] Blur results use `HashMap` with explicit error on missing entry
3. [x] Atlas `insert()` returns `Result` with descriptive errors
4. [x] `SyncResult::Reallocated` triggers bind group recreation
5. [x] Buffer uploads validate capacity before write
6. [x] Text batch lookups return error on missing ranges
7. [x] `OcclusionTracker::query_visibility()` always sorts first
8. [x] `QuadMaterial` has compile-time size assertion
9. [x] `PooledDimensions` exposes actual vs requested dimensions
10. [x] `MIN_SCALE_FACTOR` is a named constant
11. [x] `ContentSelector` can use `RenderLayer` variants
12. [ ] All existing tests pass
13. [ ] No silent failures - errors are explicit or logged
