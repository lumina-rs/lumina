# Render Layer Semantics Implementation Plan

**Status:** Complete (All 7 Phases)
**Goal:** Make layer separation explicit and type-safe, eliminating implicit z-index invariants

## Problem Statement

The backdrop rendering system currently uses an **implicit** layer separation:

### Relationship to OverlayLayer System

Lumina already has a high-level `OverlayLayer` system (`src/layout/overlay.rs`) for modals, tooltips, and dropdowns. This system:
- Manages full `ViewTree` instances as overlay content
- Provides backdrop effects (dim/blur), animation, focus trapping
- Combines quads from multiple trees, sorting by z-index

The proposed `RenderLayer` enum is **complementary**, not competing:

| Aspect | `OverlayLayer` (existing) | `RenderLayer` (proposed) |
|--------|---------------------------|--------------------------|
| Scope | Full ViewTree management | Individual quad marker |
| Use case | Modals, tooltips, dropdowns | Debug tools, simple overlays |
| Animation | Spring-based transitions | None |
| Focus | Can trap keyboard focus | N/A |
| Backdrop | Dim/blur effects | N/A |
| Complexity | High (full lifecycle) | Low (just a flag) |

**`RenderLayer::Overlay` is for quads that need "always on top" without the full `OverlayLayer` machinery** - Inspector overlays, performance metrics, simple badges.

The existing modal test (`golden_modal_above_scrim`) uses multiple ViewTrees + z-index sorting. This remains the correct approach for semantic overlays. `RenderLayer` simplifies the **compositor internals** and **debug tooling**, not the overlay system.

### Current Implicit Layer Separation

1. Callers provide separate `instances` (background) and `foreground_instances` slices
2. Internally, rendering uses `z_threshold` to filter quads by `position[2]`
3. When z-indices overlap (common when both default to 0.0), the system silently auto-offsets

This creates several issues:
- **Duplicated logic**: z-offset calculation appears in two render paths (~35 lines each)
- **Implicit invariant**: foreground z must be > background z, but nothing enforces this
- **Semantic mismatch**: API accepts logical separation, implementation uses numerical separation
- **Discoverability**: New developers must rediscover this invariant

## Solution: Explicit RenderLayer Enum

### Design Principles

1. **Type-safe layer assignment** - Callers declare intent, not implementation details
2. **Backward compatible** - Existing code continues working with sensible defaults
3. **Matches industry patterns** - Similar to Bevy's render phases, Unity's sorting layers
4. **Eliminates duplication** - Layer separation computed once, not inferred per-render-path
5. **Debug tooling integration** - Inspector/overlay quads use dedicated layer, always on top

---

## Implementation Phases

### Phase 1: Core Types (backend/buffers.rs)

**Add RenderLayer enum:**

```rust
/// Render layer for compositing order.
///
/// Layers determine the order of rendering relative to backdrop effects:
/// - `Background` quads are rendered first, then blurred for backdrop
/// - `Foreground` quads are rendered after backdrop blur is applied
/// - `Overlay` quads are rendered last, always on top (debug tools, tooltips)
///
/// Within each layer, quads are sorted by z-index (`position[2]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum RenderLayer {
    /// Rendered before backdrop blur. Default for most quads.
    #[default]
    Background = 0,
    /// Rendered after backdrop blur is applied.
    Foreground = 1,
    /// Always rendered last, on top of everything. Used by Inspector, tooltips, dropdowns.
    Overlay = 2,
}
```

**Storage strategy - use reserved flag bits:**

Current `flags` field layout (u32):
- Bits 0-7: shape_type
- Bit 8: FLAG_NEEDS_BACKDROP
- Bits 9-15: **reserved** (use bits 9-10 for layer)
- Bits 16-23: vertex_count
- Bits 24-31: reserved

```rust
// In buffers.rs
const FLAG_LAYER_SHIFT: u32 = 9;
const FLAG_LAYER_MASK: u32 = 0b11 << FLAG_LAYER_SHIFT; // bits 9-10

impl QuadInstance {
    /// Sets the render layer for backdrop compositing.
    ///
    /// # Example
    /// ```
    /// use lumina::{QuadInstance, RenderLayer};
    ///
    /// let foreground_card = QuadInstance::new()
    ///     .at(100.0, 100.0)
    ///     .size(200.0, 150.0)
    ///     .layer(RenderLayer::Foreground)
    ///     .needs_backdrop();
    /// ```
    pub const fn layer(mut self, layer: RenderLayer) -> Self {
        self.flags = (self.flags & !FLAG_LAYER_MASK) | ((layer as u32) << FLAG_LAYER_SHIFT);
        self
    }

    /// Returns the render layer for this quad.
    pub const fn render_layer(&self) -> RenderLayer {
        match (self.flags & FLAG_LAYER_MASK) >> FLAG_LAYER_SHIFT {
            1 => RenderLayer::Foreground,
            2 => RenderLayer::Overlay,
            _ => RenderLayer::Background,
        }
    }
}
```

**Update needs_backdrop() for consistency:**

```rust
impl QuadInstance {
    /// Marks this quad as needing backdrop blur and sets it to the Foreground layer.
    ///
    /// Quads with backdrop blur must be in the Foreground layer to render
    /// correctly over the blurred background.
    pub const fn needs_backdrop(self) -> Self {
        self.with_flags(self.flags | FLAG_NEEDS_BACKDROP)
            .layer(RenderLayer::Foreground)
    }
}
```

**Files changed:** `src/backend/buffers.rs`
**Lines added:** ~40
**Breaking changes:** None (backward compatible defaults)

---

### Phase 2: Sorting Infrastructure (compositor/state.rs)

**Update RenderItem to include layer:**

```rust
#[derive(Debug, Clone, Copy)]
pub(crate) enum RenderItem {
    Quad {
        index: usize,
        layer: RenderLayer,
        z: f32,
    },
    Text {
        index: usize,
        layer: RenderLayer, // Text inherits layer from context or defaults to Background
        z: f32,
    },
    // ... other variants
}

impl RenderItem {
    /// Sort key: (layer, z_index)
    /// Layer provides primary ordering, z provides secondary within layer.
    fn sort_key(&self) -> (u8, OrderedFloat<f32>) {
        match self {
            Self::Quad { layer, z, .. } => (*layer as u8, OrderedFloat(*z)),
            Self::Text { layer, z, .. } => (*layer as u8, OrderedFloat(*z)),
            // ...
        }
    }
}
```

**Update SortedRenderData construction:**

```rust
impl SortedRenderData {
    pub fn from_items(quads: &[QuadInstance], text: Vec<QueuedText>) -> Self {
        let mut items: Vec<RenderItem> = Vec::with_capacity(quads.len() + text.len());

        for (i, quad) in quads.iter().enumerate() {
            items.push(RenderItem::Quad {
                index: i,
                layer: quad.render_layer(),
                z: quad.position[2],
            });
        }

        for (i, t) in text.iter().enumerate() {
            items.push(RenderItem::Text {
                index: i,
                layer: RenderLayer::Background, // or inherit from associated quad
                z: t.position.2,
            });
        }

        // Sort by (layer, z) - layer is primary key
        items.sort_by_key(|item| item.sort_key());

        // ... rest of batching logic
    }
}
```

**Compute z_threshold from layer boundary:**

```rust
impl SortedRenderData {
    /// Returns the z-threshold separating Background from Foreground layers.
    /// All Background quads have z < threshold, all Foreground quads have z >= threshold.
    pub fn layer_z_threshold(&self) -> f32 {
        // Find max z in Background layer
        let bg_max = self.quads.iter()
            .filter(|q| q.render_layer() == RenderLayer::Background)
            .map(|q| q.position[2])
            .fold(f32::NEG_INFINITY, f32::max);

        // Threshold is just above background max
        bg_max + 0.001
    }
}
```

**Files changed:** `src/compositor/state.rs`
**Lines added:** ~30
**Lines removed:** ~10 (simplify existing z-range logic)

---

### Phase 3: Partition Logic (compositor/backdrop.rs)

**Update partition_quads to use RenderLayer:**

```rust
/// Partitions quads by render layer.
///
/// Uses the explicit `RenderLayer` on each quad. For backward compatibility,
/// quads with `needs_backdrop()` are treated as Foreground even if layer
/// wasn't explicitly set.
pub fn partition_quads(quads: &[QuadInstance]) -> PartitionedQuads<'_> {
    let mut background = Vec::new();
    let mut foreground = Vec::new();
    let mut overlay = Vec::new();

    for quad in quads {
        match quad.render_layer() {
            RenderLayer::Background => background.push(quad),
            RenderLayer::Foreground => foreground.push(quad),
            RenderLayer::Overlay => overlay.push(quad),
        }
    }

    PartitionedQuads { background, foreground, overlay }
}
```

**Files changed:** `src/compositor/backdrop.rs`
**Lines changed:** ~20

---

### Phase 4: Render Path Cleanup (compositor/render/mod.rs)

**Remove duplicated z-offset logic:**

The entire z-offset calculation block (lines 973-1012, duplicated at 1262-1300) is eliminated:

```rust
// BEFORE (duplicated in 2 places, ~35 lines each):
let background_max_z = instances.iter()
    .map(|q| q.position[2])
    .fold(f32::NEG_INFINITY, f32::max);
let foreground_min_z = foreground_instances.iter()
    .map(|q| q.position[2])
    .fold(f32::INFINITY, f32::min);
let z_offset = if foreground_min_z <= background_max_z {
    background_max_z - foreground_min_z + 1.0
} else {
    0.0
};
// ... adjustment logic ...

// AFTER (in SortedRenderData construction):
let z_threshold = render_data.layer_z_threshold();
// That's it. Layer separation is already correct.
```

**Update render_with_backdrop and render_with_solid_backdrop:**

```rust
pub fn render_with_backdrop(
    &mut self,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    request: InstanceRenderRequest<'_>,
    backdrop: &BackdropRequest<'_>,
) -> Result<(), CompositorError> {
    // Combine all quads - layer information is embedded in each quad
    let mut all_quads = request.instances.to_vec();
    all_quads.extend_from_slice(backdrop.foreground);

    // SortedRenderData handles layer-based sorting
    let render_data = SortedRenderData::from_items(&all_quads, queued_text);

    // z_threshold computed from layer boundaries, not raw z-values
    let z_threshold = render_data.layer_z_threshold();

    // ... rest of rendering unchanged ...
}
```

**Files changed:** `src/compositor/render/mod.rs`
**Lines removed:** ~70 (duplicated z-offset logic)
**Lines added:** ~10 (cleaner threshold computation)

---

### Phase 5: Public API Updates

**Update InstanceBackdropRequest (compositor/request.rs):**

```rust
/// Request for backdrop blur rendering.
///
/// The `foreground` quads should have `RenderLayer::Foreground` set.
/// This is done automatically when using `.needs_backdrop()`.
pub struct InstanceBackdropRequest<'a> {
    pub regions: &'a [BackdropRegion],
    /// Quads rendered after backdrop blur. Should use `RenderLayer::Foreground`.
    pub foreground: &'a [QuadInstance],
}
```

**Add validation in debug builds:**

```rust
#[cfg(debug_assertions)]
fn validate_layer_assignment(foreground: &[QuadInstance]) {
    for quad in foreground {
        if quad.render_layer() != RenderLayer::Foreground {
            log::warn!(
                "Quad in foreground slice has RenderLayer::Background. \
                 Use .layer(RenderLayer::Foreground) or .needs_backdrop() for correct rendering."
            );
        }
    }
}
```

**Files changed:** `src/compositor/request.rs`
**Lines added:** ~15

---

### Phase 6: Test Updates

**Update test harness (testing/compositor_harness.rs):**

```rust
impl CompositorHarness {
    pub fn render_with_backdrop(
        &mut self,
        background: &[QuadInstance],
        regions: &[BackdropRegion],
        foreground: &[QuadInstance],
        clear_color: wgpu::Color,
    ) -> Result<Vec<u8>, CompositorHarnessError> {
        // Validate foreground quads have correct layer in debug
        #[cfg(debug_assertions)]
        for quad in foreground {
            debug_assert_eq!(
                quad.render_layer(),
                RenderLayer::Foreground,
                "Foreground quads should use RenderLayer::Foreground"
            );
        }

        // ... existing implementation ...
    }
}
```

**Update golden tests to use explicit layers:**

```rust
// tests/visual/backdrop.rs
#[test]
fn test_single_backdrop_region() {
    let background = vec![
        QuadInstance::new()
            .at(0.0, 0.0)
            .size(400.0, 300.0)
            .color(Color::BLUE)
            .layer(RenderLayer::Background), // Explicit (though default)
    ];

    let foreground = vec![
        QuadInstance::new()
            .at(50.0, 50.0)
            .size(200.0, 150.0)
            .color(Color::rgba(1.0, 1.0, 1.0, 0.3))
            .layer(RenderLayer::Foreground)
            .needs_backdrop(),
    ];

    // ...
}
```

**Files changed:**
- `src/testing/compositor_harness.rs` (~10 lines)
- `tests/visual/backdrop.rs` (~20 lines)
- Other test files (~30 lines total, mechanical)

---

### Phase 7: Inspector Integration (tools/inspector.rs)

The existing `Inspector` debug tool generates overlay quads that should always render on top of everything. Currently these quads use default z-index (0.0) and rely on being appended after all other quads.

**Current code (inspector.rs:582-584):**
```rust
fn fill_quad(&self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) -> QuadInstance {
    QuadInstance::at_size(x, y, w, h).color(color.into())
}
```

**Updated to use Overlay layer:**
```rust
fn fill_quad(&self, x: f32, y: f32, w: f32, h: f32, color: [f32; 4]) -> QuadInstance {
    QuadInstance::at_size(x, y, w, h)
        .color(color.into())
        .layer(RenderLayer::Overlay)
}

fn outline_quad(&self, ...) -> QuadInstance {
    QuadInstance::at_size(x, y, w, h)
        .color(fill.into())
        .layer(RenderLayer::Overlay)
}
```

**Also update badge and help panel methods:**
```rust
pub fn render_badge(&self, x: f32, y: f32) -> Option<QuadInstance> {
    // ...
    Some(
        QuadInstance::at_size(x, y, width, height)
            .color(self.config.badge_color.into())
            .corner_radii([4.0, 4.0, 4.0, 4.0])
            .layer(RenderLayer::Overlay)  // Always on top
    )
}
```

**Benefits:**
- Inspector overlays work correctly even with backdrop effects
- No longer relies on implicit insertion order
- Explicit semantics: "this is debug visualization"
- Same pattern can be used for tooltips, dropdowns, context menus

**Other dev tools that benefit:**
- `TimelineOverlay` (physics recorder) - same pattern
- Future hot-reload status indicators
- Performance metrics overlay

**Files changed:** `src/tools/inspector.rs`, `src/tools/timeline_overlay.rs`
**Lines changed:** ~15 (add `.layer(RenderLayer::Overlay)` to quad creation)

---

## Summary

| Phase | Files | Lines Added | Lines Removed | Risk |
|-------|-------|-------------|---------------|------|
| 1. Core Types | buffers.rs | +40 | 0 | Low |
| 2. Sorting | state.rs | +30 | -10 | Medium |
| 3. Partition | backdrop.rs | +20 | -10 | Low |
| 4. Render Cleanup | render/mod.rs | +10 | -70 | Medium |
| 5. Public API | request.rs | +15 | 0 | Low |
| 6. Tests | various | +60 | -20 | Low |
| 7. Inspector | tools/inspector.rs | +10 | 0 | Low |

**Net change:** +185 / -110 = **+75 lines**, with significantly clearer semantics

---

## Migration Guide

### For Existing Code

**No changes required** - defaults preserve existing behavior:
- `QuadInstance::new()` defaults to `RenderLayer::Background`
- `.needs_backdrop()` automatically sets `RenderLayer::Foreground`

### For New Code

**Explicit is better than implicit:**

```rust
// Recommended: explicit layer assignment
let card = QuadInstance::new()
    .at(100.0, 100.0)
    .size(200.0, 150.0)
    .layer(RenderLayer::Foreground)
    .needs_backdrop();

// Still works: needs_backdrop implies Foreground
let card = QuadInstance::new()
    .at(100.0, 100.0)
    .size(200.0, 150.0)
    .needs_backdrop();
```

---

## Future Extensions

The 2-bit storage in flags supports up to 4 layers. One slot remains for future use:

```rust
pub enum RenderLayer {
    Background = 0,  // Implemented
    Foreground = 1,  // Implemented
    Overlay = 2,     // Implemented (Inspector, tooltips, dropdowns)
    Reserved = 3,    // Future: additional layer if needed
}
```

Potential use for Reserved slot:
- `Debug` layer that can be toggled independently
- `Modal` layer for dialogs that need special compositing
- Split `Overlay` into `Popup` (dropdowns) and `Toast` (notifications)

---

## Acceptance Criteria

1. [x] `RenderLayer` enum exists with `Background`, `Foreground`, and `Overlay` variants
2. [x] `.layer()` builder method works on `QuadInstance`
3. [x] `.needs_backdrop()` automatically sets `Foreground` layer
4. [x] `partition_quads()` uses `RenderLayer` instead of backdrop flag alone
5. [x] Z-offset calculation removed from render paths (no duplication)
6. [x] All existing golden tests pass without modification
7. [x] Debug assertions warn when layer assignment seems incorrect
8. [x] Documentation updated with layer semantics (in-code doc comments)
9. [x] Inspector uses `RenderLayer::Overlay` for all generated quads
10. [x] Inspector overlays render correctly over backdrop blur regions (verified via layer-based sorting)

---

## Discoverability Improvements

This refactor directly addresses the original problem: **implicit invariants that new developers must rediscover**.

### Before

A new developer working on backdrop rendering would encounter:

1. Silent failures when z-indices overlap
2. ~70 lines of duplicated "magic" z-offset code
3. No clear indication that layer separation is required
4. Debug overlays that mysteriously don't appear over backdrop regions

The only way to understand the system was to trace through render code and discover the z-threshold mechanism empirically.

### After

The type system and API surface make layer semantics obvious:

```rust
// The enum documents itself
pub enum RenderLayer {
    Background,  // "Ah, this renders first"
    Foreground,  // "This renders after backdrop blur"
    Overlay,     // "This is always on top"
}

// The builder method is discoverable via autocomplete
quad.layer(RenderLayer::Foreground)

// Debug assertions catch mistakes early
// "Quad in foreground slice has RenderLayer::Background..."
```

### Industry Precedent

This follows patterns established by mature renderers:

| Framework | Layer Concept |
|-----------|---------------|
| Bevy | `RenderPhase<Transparent2d>`, `RenderPhase<Opaque3d>` |
| Unity | Sorting Layers + Order in Layer |
| Flutter | Layer tree (`PictureLayer`, `ClipLayer`, etc.) |
| CSS | Stacking contexts with explicit `z-index` |
| Skia | `SkCanvas::saveLayer()` |

Lumina's `RenderLayer` is simpler than most (just 3-4 variants) but provides the same semantic clarity.
