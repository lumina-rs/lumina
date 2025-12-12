# Lumina Developer Ergonomics Audit

**Date:** December 2024
**Scope:** API consistency, error handling, documentation, type safety, defaults, discoverability, examples, footgun prevention

## Executive Summary

Lumina has a solid foundation with well-documented HiDPI support and thoughtful API design in the `api/` module. However, there are several ergonomics issues that could frustrate new users, particularly around API consistency, error handling, and the disconnect between the high-level View API and low-level QuadInstance rendering.

---

## Issues Found

### Critical Issues

#### 1. Compositor Silent Failure on Uninitialized State

**Location:** `src/compositor/mod.rs:294-302`, `550-556`

The `render_with_glass()`, `render_simple()`, and `render_text()` methods silently return early if the compositor isn't initialized:

```rust
let Some(ref targets) = self.render_targets else {
    return;  // Silent failure!
};
```

**Problem:** Users get no error, no indication anything is wrong. The screen just stays blank.

**Recommendation:** Either:
- Return `Result<(), CompositorError>`
- Panic with a helpful message
- Add `debug_assert!` that fires in debug builds

---

#### 2. batch() Function is a No-Op Placeholder

**Location:** `src/api/state.rs:439-446`

```rust
pub fn batch<F, R>(f: F) -> R
where
    F: FnOnce() -> R,
{
    // For now, batch is a no-op placeholder.
    f()
}
```

**Problem:** The doc comments promise batching behavior but it does nothing. Users may rely on this for performance optimization that never happens.

**Recommendation:** Either implement it or remove/hide it until implemented.

---

#### 3. Layout Methods Panic Instead of Returning Result

**Location:** `src/layout/mod.rs:27-54`

```rust
pub fn create_node(&mut self, style: Style) -> NodeId {
    self.taffy.new_leaf(style).expect("failed to create node")
}
```

**Problem:** Layout failures crash the application instead of allowing graceful error handling.

**Recommendation:** Return `Result<NodeId, LayoutError>` for all fallible operations.

---

### Important Issues

#### 4. HiDPI Requires Setting Scale Factor on Multiple Objects

**Location:** `src/compositor/mod.rs:127`, `src/text/mod.rs:68`

Users must remember to set scale factor on BOTH compositor AND text renderer:

```rust
compositor.set_scale_factor(scale);
text_renderer.set_scale_factor(scale);
```

**Problem:** Easy to forget one, leading to mismatched scaling.

**Recommendation:** Either:
- Create a unified `Display` struct that manages both
- Have TextRenderer accept compositor reference to inherit scale
- Document this requirement more prominently

---

#### 5. QuadInstance Not Re-exported but Required by All Examples

**Location:** `src/lib.rs` (missing export), used in every example

```rust
// Examples must do:
use lumina::backend::buffers::QuadInstance;  // Buried path

// Instead of:
use lumina::QuadInstance;  // More discoverable
```

**Recommendation:** Add to root exports in `src/lib.rs`:

```rust
pub use backend::buffers::{QuadInstance, TextInstance};
```

---

#### 6. View/Style API Disconnected from Rendering

**Problem:** The `View` and `Style` types are well-designed but examples mostly bypass them for raw `QuadInstance` construction. The `ViewTree::generate_quads()` method exists but isn't showcased.

**Example at:** `examples/hello_glass.rs:29-147` - 118 lines of manual QuadInstance construction

**Recommendation:** Add a "hello_view.rs" example showing:

```rust
let view = View::new()
    .with_style(|s| s.background(Color::WHITE).corner_radius(8.0));
let tree = ViewTree::new(view);
tree.compute_layout(width, height);
let quads = tree.generate_quads();
```

---

#### 7. HeadlessError Inconsistent with RenderError

**Location:** `src/backend/headless.rs:60-83` vs `src/backend/renderer.rs:10-25`

`RenderError` uses `thiserror`:

```rust
#[derive(Debug, Error)]
pub enum RenderError { ... }
```

`HeadlessError` implements traits manually:

```rust
impl std::fmt::Display for HeadlessError { ... }
impl std::error::Error for HeadlessError {}
```

**Recommendation:** Use thiserror consistently for all error types.

---

#### 8. Inconsistent Naming for Similar Operations

**Location:** Various

| Method | Issue |
|--------|-------|
| `Style::skew()` | Builder uses `skew` but field is `skew_x` |
| `View::distortion()` vs `Style::wobbly_edges()` | Same effect, different names |
| `padding_trbl()` / `margin_trbl()` | Obscure abbreviation |

**Recommendation:**
- Rename `padding_trbl` to `padding_edges` or similar
- Add `skew_x()` alias or rename field to `skew`
- Pick one name for distortion effect

---

### Nice-to-Have Improvements

#### 9. No Newtype for Logical vs Physical Pixels

**Location:** Throughout the codebase

All pixel values are `f32`, making it easy to mix up logical and physical coordinates.

**Recommendation (future):**

```rust
pub struct LogicalPixels(pub f32);
pub struct PhysicalPixels(pub f32);
```

---

#### 10. QuadInstance::transform_style is Opaque

**Location:** `src/backend/buffers.rs:159`

```rust
pub transform_style: [f32; 4],  // [skew_x, rotation, texture_mix, distortion]
```

**Problem:** Easy to put values in wrong positions.

**Recommendation:** Add builder methods:

```rust
impl QuadInstance {
    pub fn with_skew(mut self, skew: f32) -> Self { ... }
    pub fn with_rotation(mut self, radians: f32) -> Self { ... }
}
```

---

#### 11. GlassConfig Has No Builder Pattern

**Location:** `src/compositor/mod.rs:35-44`

Unlike `Style` and `AccessibilityAttrs`, `GlassConfig` has no builder methods.

---

#### 12. Color::default() Returns BLACK

**Location:** `src/api/color.rs:74-78`

While technically reasonable, `TRANSPARENT` might be more expected for UI work where you often start with invisible elements.

---

#### 13. Doc Examples Use `ignore`

**Location:** Multiple files

```rust
/// # Example
/// ```ignore  // These don't get tested!
/// View::new()...
/// ```
```

**Recommendation:** Use `no_run` if they compile but can't run, or make them fully testable.

---

## Concrete Code Suggestions

### 1. Add QuadInstance Builder (High Impact)

```rust
// src/backend/buffers.rs
impl QuadInstance {
    /// Builder: set position
    pub fn at(mut self, x: f32, y: f32) -> Self {
        self.position = [x, y];
        self
    }

    /// Builder: set size
    pub fn size(mut self, w: f32, h: f32) -> Self {
        self.size = [w, h];
        self
    }

    /// Builder: set background color
    pub fn color(mut self, r: f32, g: f32, b: f32, a: f32) -> Self {
        self.color = [r, g, b, a];
        self
    }

    /// Builder: set corner radius (uniform)
    pub fn corner_radius(mut self, r: f32) -> Self {
        self.radii = [r, r, r, r];
        self
    }

    /// Builder: add shadow
    pub fn shadow(mut self, softness: f32, color: [f32; 4], offset: [f32; 2]) -> Self {
        self.shadow_softness = softness;
        self.shadow_color = color;
        self.shadow_offset = offset;
        self
    }
}
```

**Usage becomes:**

```rust
QuadInstance::new()
    .at(50.0, 50.0)
    .size(200.0, 100.0)
    .color(0.2, 0.4, 0.8, 1.0)
    .corner_radius(8.0)
    .shadow(10.0, [0.0, 0.0, 0.0, 0.3], [2.0, 4.0])
```

---

### 2. Add Re-exports (Low Effort, High Impact)

```rust
// src/lib.rs - add these lines
pub use backend::buffers::{QuadInstance, TextInstance};
pub use compositor::GlassConfig;
```

---

### 3. Add Compositor Initialization Guard

```rust
// src/compositor/mod.rs
pub fn render_simple(...) -> Result<(), CompositorError> {
    if !self.is_initialized() {
        return Err(CompositorError::NotInitialized);
    }
    // ... rest of implementation
    Ok(())
}

#[derive(Debug, thiserror::Error)]
pub enum CompositorError {
    #[error("compositor not initialized - call initialize() first")]
    NotInitialized,
}
```

---

## Priority Summary

| Priority | Issue | Effort |
|----------|-------|--------|
| Critical | Silent compositor failure | Medium |
| Critical | batch() no-op | Low |
| Critical | Layout panics | Medium |
| Important | Dual scale_factor setting | Medium |
| Important | QuadInstance not exported | Low |
| Important | View API underutilized | Medium |
| Important | Error type inconsistency | Low |
| Important | Naming inconsistencies | Low |
| Nice-to-have | Logical/Physical newtypes | High |
| Nice-to-have | QuadInstance builder | Medium |
| Nice-to-have | GlassConfig builder | Low |

---

## Positive Findings

The audit also found several things done well:

1. **Excellent HiDPI documentation** in CLAUDE.md and module docs
2. **Consistent builder pattern** in `Style`, `View`, `AccessibilityAttrs`
3. **Good defaults** - `Default` implemented appropriately
4. **Comprehensive lib.rs exports** for high-level API types
5. **Good error messages** in `RenderError` variants
6. **Thorough test coverage** (~50+ tests across modules)
7. **app_demo.rs** is an excellent reference implementation

---

## Recommended Action Items

### Immediate (before next release)

1. Fix compositor silent failures - add error returns or debug assertions
2. Either implement `batch()` or mark it `#[doc(hidden)]` with a TODO
3. Add `QuadInstance` and `TextInstance` to root exports

### Short-term

4. Add QuadInstance builder methods for ergonomic construction
5. Standardize error types with thiserror
6. Add a minimal "hello_view.rs" example showcasing the View API
7. Rename `padding_trbl` / `margin_trbl` to clearer names

### Medium-term

8. Consider unified HiDPI configuration (single point of scale_factor)
9. Add `Result` return types to Layout methods
10. Convert doc examples from `ignore` to `no_run` or testable

### Long-term

11. Investigate newtype pattern for Logical/Physical pixel distinction
12. Consider typestate pattern for Compositor (Uninitialized -> Initialized)
