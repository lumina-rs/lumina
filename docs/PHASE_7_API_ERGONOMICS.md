# Phase 7: API Ergonomics & Error Handling (ITERATIVE)

**Goal:** Fix breaking API issues while pre-1.0 to establish a stable, ergonomic foundation.

**Estimated Scope:** ~500-800 lines of code changes (initial pass), plus ongoing reviews

> **IMPORTANT: This phase is iterative.** The initial pass (7.1-7.7) establishes API patterns.
> After each subsequent phase (8-12), Phase 7 must be re-run as a review pass to ensure
> new APIs meet the same ergonomic standards. See [Phase 7 Review Process](#phase-7-review-process) below.

---

## 7.1: Replace Silent Failures with Result Types

**Problem:** `Compositor` methods silently return if not initialized (`src/compositor/mod.rs:294-302`).

**Current Code:**
```rust
pub fn render_simple(&mut self, ...) {
    let Some(surface_texture) = &self.surface_texture else { return };
    // ...
}
```

**Solution:**
```rust
#[derive(Debug, thiserror::Error)]
pub enum CompositorError {
    #[error("Compositor not initialized - call begin_frame() first")]
    NotInitialized,
    #[error("Surface texture not acquired")]
    NoSurfaceTexture,
    #[error("Render error: {0}")]
    Render(#[from] RenderError),
}

pub fn render_simple(&mut self, ...) -> Result<(), CompositorError> {
    let surface_texture = self.surface_texture
        .as_ref()
        .ok_or(CompositorError::NoSurfaceTexture)?;
    // ...
    Ok(())
}
```

**Files to Modify:**
- `src/compositor/mod.rs` - All render methods
- `src/compositor/error.rs` - New error types (create file)
- `src/lib.rs` - Export `CompositorError`

**Migration Guide:**
```rust
// Before
compositor.render_simple(&mut encoder, &view, &quads);

// After
compositor.render_simple(&mut encoder, &view, &quads)?;
// or
compositor.render_simple(&mut encoder, &view, &quads)
    .expect("render failed");
```

---

## 7.2: Replace Panics with Result in Layout

**Problem:** `Layout::new()` uses `.expect()` which panics on failure (`src/layout/mod.rs:27-54`).

**Current Code:**
```rust
impl Layout {
    pub fn new() -> Self {
        Self {
            taffy: TaffyTree::new(),
            root: taffy.new_leaf(Style::DEFAULT).expect("failed to create root"),
        }
    }
}
```

**Solution:**
```rust
#[derive(Debug, thiserror::Error)]
pub enum LayoutError {
    #[error("Failed to create layout node: {0}")]
    NodeCreation(#[from] taffy::TaffyError),
    #[error("Layout computation failed: {0}")]
    Computation(String),
}

impl Layout {
    pub fn new() -> Result<Self, LayoutError> {
        let mut taffy = TaffyTree::new();
        let root = taffy.new_leaf(Style::DEFAULT)?;
        Ok(Self { taffy, root })
    }
}
```

**Files to Modify:**
- `src/layout/mod.rs` - Constructor and layout methods
- `src/layout/error.rs` - New error types (create file)
- `src/lib.rs` - Export `LayoutError`

---

## 7.3: Re-export Key Types from Crate Root

**Problem:** Users must use full paths like `lumina::backend::buffers::QuadInstance`.

**Current `lib.rs` exports:**
```rust
pub use api::{Color, Style, TextureId, View};
pub use backend::Renderer;
// Missing: QuadInstance, TextInstance, etc.
```

**Solution - Add to `src/lib.rs`:**
```rust
// Core types
pub use api::{Color, Style, TextureId, View};
pub use api::state::{Signal, Effect, Computed, batch, effect, memo};
pub use api::display::DisplayConfig;

// Rendering primitives
pub use backend::buffers::{QuadInstance, TextInstance, QuadVertex};
pub use backend::Renderer;
pub use backend::textures::TextureManager;

// Compositor
pub use compositor::Compositor;
pub use compositor::BackdropConfig;

// Layout
pub use layout::Layout;

// Engine
pub use engine::{Engine, InterpolatedState, QuadState, DamageTracker};

// Text
pub use text::{TextRenderer, TextTransform, GlyphAtlas};

// Errors
pub use compositor::CompositorError;
pub use layout::LayoutError;
pub use backend::RenderError;
```

**Files to Modify:**
- `src/lib.rs` - Add re-exports
- Ensure all types have `pub` visibility

---

## 7.4: Add Builder Pattern to QuadInstance and TextInstance

**Problem:** `QuadInstance` requires verbose struct initialization.

**Current Usage:**
```rust
let quad = QuadInstance {
    position: [100.0, 100.0],
    size: [200.0, 150.0],
    color: [1.0, 0.0, 0.0, 1.0],
    radii: [8.0, 8.0, 8.0, 8.0],
    border_width: 0.0,
    border_color: [0.0; 4],
    shadow_softness: 0.0,
    shadow_color: [0.0; 4],
    shadow_offset: [0.0; 2],
    transform_style: [0.0; 4],
    texture_params: [0.0; 4],
};
```

**Solution - Add builder methods:**
```rust
impl QuadInstance {
    /// Create a new quad at position with size
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            position: [x, y],
            size: [width, height],
            color: [1.0, 1.0, 1.0, 1.0],
            radii: [0.0; 4],
            border_width: 0.0,
            border_color: [0.0; 4],
            shadow_softness: 0.0,
            shadow_color: [0.0; 4],
            shadow_offset: [0.0; 2],
            transform_style: [0.0; 4],
            texture_params: [0.0; 4],
        }
    }

    /// Set position
    pub fn at(mut self, x: f32, y: f32) -> Self {
        self.position = [x, y];
        self
    }

    /// Set size
    pub fn size(mut self, width: f32, height: f32) -> Self {
        self.size = [width, height];
        self
    }

    /// Set color from Color type
    pub fn color(mut self, color: Color) -> Self {
        self.color = color.to_linear();
        self
    }

    /// Set RGBA color directly
    pub fn rgba(mut self, r: f32, g: f32, b: f32, a: f32) -> Self {
        self.color = [r, g, b, a];
        self
    }

    /// Set uniform corner radius
    pub fn corner_radius(mut self, radius: f32) -> Self {
        self.radii = [radius; 4];
        self
    }

    /// Set per-corner radii (top-left, top-right, bottom-right, bottom-left)
    pub fn corner_radii(mut self, tl: f32, tr: f32, br: f32, bl: f32) -> Self {
        self.radii = [tl, tr, br, bl];
        self
    }

    /// Add border
    pub fn border(mut self, width: f32, color: Color) -> Self {
        self.border_width = width;
        self.border_color = color.to_linear();
        self
    }

    /// Add shadow
    pub fn shadow(mut self, softness: f32, color: Color, offset_x: f32, offset_y: f32) -> Self {
        self.shadow_softness = softness;
        self.shadow_color = color.to_linear();
        self.shadow_offset = [offset_x, offset_y];
        self
    }

    /// Set skew (horizontal shear)
    pub fn skew(mut self, skew_x: f32) -> Self {
        self.transform_style[0] = skew_x;
        self
    }

    /// Set rotation in radians
    pub fn rotation(mut self, radians: f32) -> Self {
        self.transform_style[1] = radians;
        self
    }

    /// Set texture mix (0.0 = color only, 1.0 = texture only)
    pub fn texture_mix(mut self, mix: f32) -> Self {
        self.transform_style[2] = mix;
        self
    }

    /// Set distortion strength for wobbly edges
    pub fn distortion(mut self, strength: f32) -> Self {
        self.transform_style[3] = strength;
        self
    }

    /// Set texture ID and tiling
    pub fn texture(mut self, id: u32, tile_x: f32, tile_y: f32) -> Self {
        self.texture_params = [id as f32, tile_x, tile_y, 0.0];
        self
    }
}
```

**New Usage:**
```rust
let quad = QuadInstance::new(100.0, 100.0, 200.0, 150.0)
    .color(Color::RED)
    .corner_radius(8.0)
    .shadow(12.0, Color::BLACK.with_alpha(0.3), 4.0, 4.0);
```

**Files to Modify:**
- `src/backend/buffers.rs` - Add builder methods to `QuadInstance` and `TextInstance`

---

## 7.5: Unify HiDPI Scale Factor API

**Problem:** Must set scale factor on both Compositor AND TextRenderer separately.

**Current:**
```rust
compositor.set_scale_factor(scale);
text_renderer.set_scale_factor(scale);  // Easy to forget!
```

**Solution - Option A: Compositor owns TextRenderer's scale**
```rust
impl Compositor {
    pub fn set_scale_factor(&mut self, scale: f32) {
        self.scale_factor = scale;
        // Also update any associated text renderer
    }

    /// Set scale factor and sync with text renderer
    pub fn set_scale_factor_with_text(&mut self, scale: f32, text_renderer: &mut TextRenderer) {
        self.scale_factor = scale;
        text_renderer.set_scale_factor(scale);
    }
}
```

**Solution - Option B: DisplayConfig central authority (preferred)**
```rust
pub struct DisplayConfig {
    scale_factor: f32,
    // ... other display settings
}

impl DisplayConfig {
    pub fn apply(&self, compositor: &mut Compositor, text_renderer: &mut TextRenderer) {
        compositor.set_scale_factor(self.scale_factor);
        text_renderer.set_scale_factor(self.scale_factor);
    }
}
```

**Files to Modify:**
- `src/api/display.rs` - Add `apply()` method
- `src/compositor/mod.rs` - Add convenience method
- Update examples to use unified approach

---

## 7.6: Standardize Naming Conventions

**Problem:** Inconsistent naming between builder methods and internal fields.

| Current | Proposed | Reason |
|---------|----------|--------|
| `Style::skew()` → `skew_x` field | Keep `skew()`, rename field to `skew` | Builder is cleaner |
| `distortion()` vs `wobbly_edges` | Standardize on `distortion` | Match shader naming |
| `padding_trbl()` | Add `padding_top_right_bottom_left()` alias | Clearer, keep short version too |

**Files to Modify:**
- `src/api/style.rs` - Rename fields, add aliases
- `src/backend/buffers.rs` - Update field names if needed
- `src/backend/shaders/sdf.wgsl` - Add comments mapping Rust names to shader uniforms

---

## 7.7: Implement batch() Properly or Remove

**Problem:** `batch()` in `src/api/state.rs:439-446` is documented but does nothing.

**Current Code:**
```rust
pub fn batch<F: FnOnce()>(f: F) {
    // TODO: Implement batching
    f();
}
```

**Solution A - Implement properly:**
```rust
thread_local! {
    static BATCHING: Cell<bool> = Cell::new(false);
    static PENDING_EFFECTS: RefCell<Vec<EffectId>> = RefCell::new(Vec::new());
}

pub fn batch<F: FnOnce(), R>(f: F) -> R {
    let was_batching = BATCHING.with(|b| b.replace(true));
    let result = f();
    if !was_batching {
        BATCHING.with(|b| b.set(false));
        // Run all pending effects
        PENDING_EFFECTS.with(|effects| {
            for effect_id in effects.borrow_mut().drain(..) {
                run_effect(effect_id);
            }
        });
    }
    result
}
```

**Solution B - Remove and document limitation:**
```rust
// Remove batch() entirely, update docs to explain signals are immediate
```

**Recommendation:** Implement Solution A - batching is important for performance with many signal updates.

**Files to Modify:**
- `src/api/state.rs` - Implement batching logic
- Add tests for batch behavior

---

## Testing Requirements

**Target: 100% coverage for all new code. Minimum 20 new tests.**

### 7.1 Tests: Compositor Error Handling

```rust
// tests/phase7_compositor_errors.rs

#[test]
fn render_simple_without_begin_frame_returns_error() {
    let mut compositor = Compositor::new(...);
    // Don't call begin_frame()
    let result = compositor.render_simple(&mut encoder, &view, &[]);
    assert!(matches!(result, Err(CompositorError::NotInitialized)));
}

#[test]
fn render_simple_after_end_frame_returns_error() {
    let mut compositor = setup_compositor();
    compositor.begin_frame().unwrap();
    compositor.end_frame().unwrap();
    // Surface texture consumed
    let result = compositor.render_simple(&mut encoder, &view, &[]);
    assert!(matches!(result, Err(CompositorError::NoSurfaceTexture)));
}

#[test]
fn compositor_error_display_is_actionable() {
    let err = CompositorError::NotInitialized;
    let msg = err.to_string();
    assert!(msg.contains("begin_frame"), "Error should mention solution");
}

#[test]
fn compositor_error_is_send_sync() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<CompositorError>();
}
```

### 7.2 Tests: Layout Error Handling

```rust
// tests/phase7_layout_errors.rs

#[test]
fn layout_new_returns_ok() {
    let result = Layout::new();
    assert!(result.is_ok());
}

#[test]
fn layout_error_from_taffy_error() {
    // Trigger a taffy error condition
    let err = LayoutError::NodeCreation(taffy::TaffyError::...);
    assert!(err.to_string().contains("node"));
}

#[test]
fn layout_compute_with_invalid_node_returns_error() {
    let mut layout = Layout::new().unwrap();
    let invalid_node = NodeId::from(9999);
    let result = layout.compute(invalid_node);
    assert!(matches!(result, Err(LayoutError::Computation(_))));
}
```

### 7.3 Tests: Re-exports

```rust
// tests/phase7_reexports.rs

#[test]
fn quad_instance_reexported_from_root() {
    // This test ensures the re-export exists at compile time
    let _: lumina::QuadInstance = lumina::QuadInstance::new(0.0, 0.0, 1.0, 1.0);
}

#[test]
fn text_instance_reexported_from_root() {
    let _: lumina::TextInstance;
}

#[test]
fn all_error_types_reexported() {
    let _: lumina::CompositorError;
    let _: lumina::LayoutError;
    let _: lumina::RenderError;
}

#[test]
fn state_types_reexported() {
    let signal: lumina::Signal<i32> = lumina::Signal::new(42);
    let _: lumina::Effect;
    let _: lumina::Computed<i32>;
}
```

### 7.4 Tests: QuadInstance Builder

```rust
// src/backend/buffers.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quad_new_creates_white_quad() {
        let q = QuadInstance::new(10.0, 20.0, 100.0, 50.0);
        assert_eq!(q.position, [10.0, 20.0]);
        assert_eq!(q.size, [100.0, 50.0]);
        assert_eq!(q.color, [1.0, 1.0, 1.0, 1.0]); // White default
    }

    #[test]
    fn quad_builder_chains_correctly() {
        let q = QuadInstance::new(0.0, 0.0, 10.0, 10.0)
            .color(Color::RED)
            .corner_radius(5.0)
            .shadow(10.0, Color::BLACK, 2.0, 2.0);

        assert_eq!(q.color[0], 1.0); // Red
        assert_eq!(q.radii, [5.0, 5.0, 5.0, 5.0]);
        assert_eq!(q.shadow_softness, 10.0);
    }

    #[test]
    fn quad_at_updates_position() {
        let q = QuadInstance::new(0.0, 0.0, 10.0, 10.0).at(50.0, 60.0);
        assert_eq!(q.position, [50.0, 60.0]);
    }

    #[test]
    fn quad_corner_radii_sets_all_corners() {
        let q = QuadInstance::new(0.0, 0.0, 10.0, 10.0)
            .corner_radii(1.0, 2.0, 3.0, 4.0);
        assert_eq!(q.radii, [1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn quad_transform_methods_work() {
        let q = QuadInstance::new(0.0, 0.0, 10.0, 10.0)
            .skew(0.5)
            .rotation(1.57)
            .distortion(0.3);

        assert_eq!(q.transform_style[0], 0.5);  // skew
        assert_eq!(q.transform_style[1], 1.57); // rotation
        assert_eq!(q.transform_style[3], 0.3);  // distortion
    }

    #[test]
    fn quad_texture_sets_params() {
        let q = QuadInstance::new(0.0, 0.0, 10.0, 10.0)
            .texture(5, 2.0, 3.0);

        assert_eq!(q.texture_params[0], 5.0);
        assert_eq!(q.texture_params[1], 2.0);
        assert_eq!(q.texture_params[2], 3.0);
    }
}
```

### 7.5 Tests: HiDPI Unification

```rust
// src/api/display.rs (inline tests)

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_config_apply_sets_both_scale_factors() {
        let config = DisplayConfig::new(2.0);
        let mut compositor = MockCompositor::new();
        let mut text_renderer = MockTextRenderer::new();

        config.apply(&mut compositor, &mut text_renderer);

        assert_eq!(compositor.scale_factor(), 2.0);
        assert_eq!(text_renderer.scale_factor(), 2.0);
    }

    #[test]
    fn display_config_default_scale_is_one() {
        let config = DisplayConfig::default();
        assert_eq!(config.scale_factor(), 1.0);
    }
}
```

### 7.6 Tests: Naming Conventions

```rust
// tests/phase7_naming.rs

#[test]
fn style_skew_maps_to_transform() {
    let style = Style::new().skew(0.5);
    // Verify internal field is set correctly
    assert_eq!(style.skew, 0.5);
}

#[test]
fn style_distortion_alias_works() {
    let s1 = Style::new().distortion(1.0);
    let s2 = Style::new().wobbly_edges(1.0); // Alias if kept
    assert_eq!(s1.distortion, s2.distortion);
}
```

### 7.7 Tests: batch() Implementation

```rust
// src/api/state.rs (inline tests)

#[cfg(test)]
mod batch_tests {
    use super::*;

    #[test]
    fn batch_defers_effect_execution() {
        let call_count = Rc::new(Cell::new(0));
        let count_clone = call_count.clone();

        let signal = Signal::new(0);
        let _effect = effect({
            let signal = signal.clone();
            move || {
                signal.get();
                count_clone.set(count_clone.get() + 1);
            }
        });

        // Initial effect runs once
        assert_eq!(call_count.get(), 1);

        // Multiple updates in batch should only trigger effect once
        batch(|| {
            signal.set(1);
            signal.set(2);
            signal.set(3);
        });

        assert_eq!(call_count.get(), 2); // Only one additional run
    }

    #[test]
    fn batch_returns_closure_result() {
        let result = batch(|| 42);
        assert_eq!(result, 42);
    }

    #[test]
    fn nested_batch_only_flushes_at_outer() {
        let call_count = Rc::new(Cell::new(0));
        let count_clone = call_count.clone();

        let signal = Signal::new(0);
        let _effect = effect({
            let signal = signal.clone();
            move || {
                signal.get();
                count_clone.set(count_clone.get() + 1);
            }
        });

        batch(|| {
            signal.set(1);
            batch(|| {
                signal.set(2);
            });
            signal.set(3);
        });

        assert_eq!(call_count.get(), 2); // Initial + one batch
    }
}
```

### Integration Tests

```rust
// tests/phase7_integration.rs

#[test]
fn full_render_pipeline_with_new_error_handling() {
    let mut compositor = Compositor::new(...)?;
    let layout = Layout::new()?;

    compositor.begin_frame()?;

    let quads = vec![
        QuadInstance::new(0.0, 0.0, 100.0, 100.0)
            .color(Color::RED)
            .corner_radius(8.0),
    ];

    compositor.render_simple(&mut encoder, &view, &quads)?;
    compositor.end_frame()?;

    Ok(())
}

#[test]
fn error_propagation_through_question_mark() {
    fn render_ui() -> Result<(), CompositorError> {
        let mut compositor = Compositor::new(...)?;
        compositor.render_simple(...)?;
        Ok(())
    }

    // Should compile and return appropriate error
    let result = render_ui();
    assert!(result.is_err());
}
```

### Doc Tests

Ensure all doc examples compile:

```rust
/// Creates a new QuadInstance at the given position with the given size.
///
/// # Examples
///
/// ```
/// use lumina::QuadInstance;
///
/// let quad = QuadInstance::new(10.0, 20.0, 100.0, 50.0);
/// assert_eq!(quad.position, [10.0, 20.0]);
/// ```
pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self { ... }
```

### Test Coverage Checklist

- [ ] `CompositorError` - all variants tested
- [ ] `LayoutError` - all variants tested
- [ ] `QuadInstance::new()` - default values verified
- [ ] `QuadInstance` builder - all methods tested
- [ ] `TextInstance` builder - all methods tested
- [ ] `DisplayConfig::apply()` - both renderers updated
- [ ] `batch()` - deferred execution verified
- [ ] `batch()` - nested batches work correctly
- [ ] All re-exports compile
- [ ] Doc tests pass
- [ ] Error messages are actionable (contain solution hints)

## Breaking Change Summary

| Change | Migration Difficulty |
|--------|---------------------|
| Compositor returns Result | Easy - add `?` or `.expect()` |
| Layout returns Result | Easy - add `?` or `.expect()` |
| Re-exports | Non-breaking (additive) |
| QuadInstance builder | Non-breaking (additive) |
| HiDPI unification | Easy - use new helper |
| Naming standardization | Search/replace |
| batch() implementation | Non-breaking (fixes existing API) |

---

## Verification Checklist (Initial Pass)

- [ ] All examples compile and run
- [ ] All existing tests pass
- [ ] New tests added for error cases
- [ ] `cargo doc` generates clean documentation
- [ ] No new clippy warnings
- [ ] CLAUDE.md updated with new patterns

---

## Phase 7 Review Process

After completing each subsequent phase (8-12), run through this review process to ensure new APIs meet ergonomic standards.

### Review Checklist

For each new public type introduced in a phase:

#### 1. Error Handling
- [ ] All fallible operations return `Result<T, E>`, never panic
- [ ] Error types derive `Debug` and implement `std::error::Error` (via `thiserror`)
- [ ] Error messages are actionable ("call X first" not just "invalid state")
- [ ] No silent failures (empty returns on error conditions)

#### 2. Re-exports
- [ ] All new public types added to `src/lib.rs` re-exports
- [ ] Types organized by category (platform, dev-tools, etc.)
- [ ] Feature-gated types use `#[cfg(feature = "...")]` on re-exports

#### 3. Builder Patterns
- [ ] Structs with 3+ fields have `::new()` constructor
- [ ] Builder methods return `Self` for chaining
- [ ] Builder methods are documented with examples
- [ ] Default values are sensible (not zero/empty where inappropriate)

#### 4. Naming Conventions
- [ ] Type names are PascalCase
- [ ] Method names are snake_case
- [ ] Consistent with existing patterns (e.g., `set_X` not `with_X` for mutating methods)
- [ ] No abbreviations unless universally understood (ok: `a11y`, `HiDPI`; bad: `cfg`, `mgr`)

#### 5. Documentation
- [ ] All public types have doc comments
- [ ] All public methods have doc comments
- [ ] Examples compile (`cargo test --doc`)
- [ ] Error conditions documented

### Phase-Specific Review Items

#### After Phase 8 (WASM)
| Type | Checks |
|------|--------|
| `WebContext` | Builder for canvas ID, Result on creation failure |
| `WebError` | Actionable messages, thiserror derive |
| `LuminaApp` | Re-export under `#[cfg(target_arch = "wasm32")]` |
| `NumberSignal` | Consistent with existing `Signal<T>` API |
| `WebAccessibilityBridge` | Follows existing a11y patterns |

#### After Phase 9 (DRM/KMS)
| Type | Checks |
|------|--------|
| `DrmDevice` | `::open()` and `::open_default()` return Result |
| `DrmError` | Descriptive variants (not just `IoError(io::Error)`) |
| `DisplayConfig` | Builder for mode selection |
| `DumbBuffer` | Clear ownership semantics, Drop impl |
| `InputProcessor` | Consistent with potential future winit input |
| `InputEvent` | Enum variants match winit style where applicable |

#### After Phase 10 (Dev Tools)
| Type | Checks |
|------|--------|
| `ThemeFile` | Serde derives, validation on load |
| `StyleDef` | Builder pattern for programmatic construction |
| `HotReloader` | `::new()` returns Result, clear lifecycle |
| `Inspector` | Toggle method, not `set_enabled(bool)` |
| `PhysicsRecorder` | Consistent duration/time types (use `Duration`) |

#### After Phase 11 (Game Integration)
| Type | Checks |
|------|--------|
| `OverlayConfig` | Builder with `Default` impl |
| `OverlayCompositor` | `::from_device()` matches `Compositor` pattern |
| `OverlayInputEvent` | Compatible with both winit and custom input |
| `InputResult` | Simple enum, not struct with bool |
| `QuadBuilder` (Bevy) | Mirrors `QuadInstance` builder exactly |

#### After Phase 12 (Embedded)
| Type | Checks |
|------|--------|
| `StaticQuadBuffer<N>` | Const generic, `::new()` is const |
| `FrameAllocator` | Clear reset semantics |
| `ObjectPool<T>` | Generic, handle-based access |
| Feature flags | Don't break existing default builds |

### Review Automation

Consider adding CI checks:

```yaml
# .github/workflows/api-review.yml
- name: Check re-exports
  run: |
    # Ensure all pub types in src/ are re-exported from lib.rs
    ./scripts/check_reexports.sh

- name: Check error handling
  run: |
    # Grep for .expect() and .unwrap() in non-test code
    ! grep -r "\.expect\|\.unwrap" src/ --include="*.rs" | grep -v "#\[cfg(test)\]" | grep -v "// SAFETY:"

- name: Check documentation
  run: |
    cargo doc --no-deps 2>&1 | grep -i "warning" && exit 1 || exit 0
```

### Sign-off Template

After each phase review, add to the phase's PR:

```markdown
## Phase 7 Review Sign-off

- [x] Error handling: All new APIs return Result
- [x] Re-exports: Added to lib.rs under appropriate feature flags
- [x] Builders: QuadBuilder and OverlayConfig have builder patterns
- [x] Naming: Consistent with existing conventions
- [x] Documentation: All public APIs documented

Reviewed by: @username
Date: YYYY-MM-DD
```
