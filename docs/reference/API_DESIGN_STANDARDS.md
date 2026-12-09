# API Design Standards

**Purpose:** Establish consistent, ergonomic API patterns across Lumina. Apply these standards when designing new APIs or reviewing existing ones.

---

## 1. Error Handling

### Principle: Use Result types for fallible operations. Never silently fail or panic.

**Do:**
```rust
pub fn render(&mut self, ...) -> Result<(), RenderError> {
    let surface = self.surface.as_ref()
        .ok_or(RenderError::NotInitialized)?;
    // ...
    Ok(())
}
```

**Don't:**
```rust
// Silent failure - caller has no idea it didn't work
pub fn render(&mut self, ...) {
    let Some(surface) = &self.surface else { return };
    // ...
}

// Panic - crashes the program
pub fn new() -> Self {
    Self {
        root: tree.new_leaf(Style::DEFAULT).expect("failed"),
    }
}
```

### Error Type Guidelines

- Derive `Debug` and implement `std::error::Error` (use `thiserror`)
- Make error messages **actionable** - tell the user how to fix it
- Include context about what operation failed

```rust
#[derive(Debug, thiserror::Error)]
pub enum CompositorError {
    #[error("Compositor not initialized - call begin_frame() first")]
    NotInitialized,

    #[error("Failed to acquire surface texture: {0}")]
    SurfaceAcquire(String),
}
```

---

## 2. Builder Patterns

### Principle: Types with 3+ fields should use builders for ergonomic construction.

**Do:**
```rust
let quad = QuadInstance::new(100.0, 100.0, 200.0, 150.0)
    .color(Color::RED)
    .corner_radius(8.0)
    .shadow(12.0, Color::BLACK.with_alpha(0.3), 4.0, 4.0);
```

**Don't:**
```rust
let quad = QuadInstance {
    position: [100.0, 100.0],
    size: [200.0, 150.0],
    color: [1.0, 0.0, 0.0, 1.0],
    radii: [8.0, 8.0, 8.0, 8.0],
    border_width: 0.0,
    border_color: [0.0; 4],
    shadow_softness: 12.0,
    shadow_color: [0.0, 0.0, 0.0, 0.3],
    shadow_offset: [4.0, 4.0],
    // ... 5 more fields
};
```

### Builder Guidelines

- `::new()` takes only required parameters, sets sensible defaults for the rest
- Builder methods consume `self` and return `Self` for chaining
- Provide both convenience methods (`corner_radius(r)`) and precise methods (`corner_radii(tl, tr, br, bl)`)
- Default values should be sensible (white color, zero padding, etc.), not arbitrary

```rust
impl MyType {
    pub fn new(required_param: T) -> Self {
        Self {
            required: required_param,
            optional_a: default_value(),
            optional_b: default_value(),
        }
    }

    pub fn with_option_a(mut self, value: A) -> Self {
        self.optional_a = value;
        self
    }
}
```

---

## 3. Re-exports

### Principle: Users should access common types from the crate root, not deep module paths.

**Do:**
```rust
use lumina::{QuadInstance, Color, Compositor, CompositorError};
```

**Don't:**
```rust
use lumina::backend::buffers::QuadInstance;
use lumina::api::Color;
use lumina::compositor::Compositor;
use lumina::compositor::error::CompositorError;
```

### Re-export Guidelines

- All public types users commonly need should be re-exported from `lib.rs`
- Organize re-exports by category with comments
- Feature-gated types use `#[cfg(feature = "...")]` on the re-export

```rust
// src/lib.rs

// Core types
pub use api::{Color, Style, View};

// Rendering
pub use backend::buffers::{QuadInstance, TextInstance};
pub use compositor::{Compositor, BackdropConfig};

// Errors
pub use compositor::CompositorError;
pub use layout::LayoutError;

// Platform-specific (feature-gated)
#[cfg(feature = "drm")]
pub use platform::drm::{DrmDevice, DrmError};
```

---

## 4. Naming Conventions

### Principle: Names should be consistent, clear, and follow Rust conventions.

| Category | Convention | Examples |
|----------|------------|----------|
| Types | PascalCase | `QuadInstance`, `RenderError` |
| Methods | snake_case | `set_color()`, `corner_radius()` |
| Mutating setters | `set_*` | `set_scale_factor()` |
| Builder methods | descriptive verb/noun | `color()`, `with_border()`, `corner_radius()` |
| Getters | noun (no `get_` prefix) | `scale_factor()`, `size()` |
| Predicates | `is_*`, `has_*` | `is_visible()`, `has_focus()` |

### Avoid

- Abbreviations unless universally understood (`a11y`, `HiDPI` are ok; `cfg`, `mgr`, `ctx` are not)
- Inconsistent naming for the same concept (don't mix `distortion` and `wobbly_edges`)
- Generic names that don't describe the purpose (`data`, `value`, `item`)

---

## 5. API Consistency

### Principle: Related operations should have consistent patterns.

**Unified Configuration:**
When multiple components need the same setting, provide a single point of control.

```rust
// Good: Single source of truth
impl DisplayConfig {
    pub fn apply(&self, compositor: &mut Compositor, text: &mut TextRenderer) {
        compositor.set_scale_factor(self.scale_factor);
        text.set_scale_factor(self.scale_factor);
    }
}

// Bad: Easy to forget one
compositor.set_scale_factor(scale);
text_renderer.set_scale_factor(scale);  // What if you forget this?
```

**Consistent Return Types:**
Similar operations should return similar types.

```rust
// Good: All fallible constructors return Result
impl Layout { pub fn new() -> Result<Self, LayoutError> { ... } }
impl Compositor { pub fn new(device: &Device) -> Result<Self, CompositorError> { ... } }

// Bad: Inconsistent - one panics, one returns Result
impl Layout { pub fn new() -> Self { ... } }  // panics internally
impl Compositor { pub fn new(device: &Device) -> Result<Self, CompositorError> { ... } }
```

---

## 6. Documentation

### Principle: All public APIs must be documented with examples.

```rust
/// Creates a new quad at the given position with the given size.
///
/// The quad starts with a white color and no effects. Use builder
/// methods to customize appearance.
///
/// # Arguments
///
/// * `x`, `y` - Position in logical pixels
/// * `width`, `height` - Size in logical pixels
///
/// # Examples
///
/// ```
/// use lumina::QuadInstance;
///
/// let quad = QuadInstance::new(10.0, 20.0, 100.0, 50.0)
///     .color(Color::RED)
///     .corner_radius(8.0);
/// ```
pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self { ... }
```

### Documentation Guidelines

- All public types, methods, and functions have doc comments
- Include at least one example for non-trivial APIs
- Document error conditions and when `Result::Err` is returned
- Doc examples must compile (`cargo test --doc`)

---

## 7. Enums Over Booleans

### Principle: Use enums for options with distinct meanings, not booleans or structs with boolean fields.

**Do:**
```rust
pub enum EventResult {
    /// Event was handled, stop propagation
    Consume,
    /// Event was handled, capture pointer for dragging
    ConsumeAndCapture,
    /// Release any existing pointer capture
    Release,
    /// Event not handled, continue propagation
    Propagate,
}
```

**Don't:**
```rust
pub struct EventResult {
    pub consumed: bool,
    pub capture_pointer: bool,
    pub release_pointer: bool,
}
```

Enums are self-documenting, prevent invalid states (can't set both `capture` and `release`), and work well with `match` for exhaustive handling.

---

## 8. Structure Selection: Avoiding Artificial Constraints

### Principle: Choose data structures that match how features will actually be used, not how they're categorized.

When designing types that represent configurations or feature sets, always ask:

1. **"What do established standards do?"** - CSS, Core Animation, WinUI, Flutter, or the dominant framework in the domain. If they use a flat structure, there's usually a reason.

2. **"What user workflows does this block?"** - If your structure prevents valid combinations, it's the wrong structure.

3. **"Am I categorizing or enabling?"** - Enums categorize (pick one). Flat structs enable (combine any).

### When to Use Flat Structures (Orthogonal Features)

Use a flat structure with optional/default fields when features can be **freely combined**:

**Do:**
```rust
/// Material properties - all effects are independent and composable.
pub struct Material {
    // Each effect is optional (zero/default = disabled)
    pub border_width: f32,
    pub border_color: Color,
    pub shadow_softness: f32,
    pub texture_id: TextureId,  // 0 = no texture
    pub backdrop_blur: bool,
    pub gradient: Option<Gradient>,
}

// Users can combine ANY effects:
let glass_card = Material::new()
    .backdrop_blur(true)
    .texture(noise, 0.1)
    .border(1.0, Color::WHITE)
    .shadow(20.0, Color::BLACK);
```

This matches modern compositor layers (such as CSS / Core Animation), which have independent properties for background color, border width, texture contents, and backdrop filters - all combinable.

**Don't:**
```rust
/// WRONG: Enum creates artificial mutual exclusivity
pub enum Material {
    Solid(SolidMaterial),
    Textured(TexturedMaterial),
    Backdrop(BackdropMaterial),
}

// Users CANNOT have texture + backdrop blur together!
// They must pick ONE variant.
```

### When to Use Enums (Mutually Exclusive Choices)

Use enums when options are **genuinely mutually exclusive**:

```rust
/// Correct: These are truly exclusive algorithms
pub enum BlurAlgorithm {
    Gaussian,
    Kawase,
    DualFilter,
}

/// Correct: Rotation can only be specified one way
pub enum Rotation3D {
    None,
    AxisAngle { axis: [f32; 3], degrees: f32 },
    Euler { x: f32, y: f32, z: f32 },
    Quaternion([f32; 4]),
}
```

### The Composition Trap

Embedding a "base" struct in variants seems DRY but creates problems:

```rust
// PROBLEMATIC: Composition creates ambiguity
pub struct BackdropMaterial {
    pub base: SolidMaterial,  // What does base.gradient mean here?
    pub vibrancy: f32,
}
```

Issues:
- **Ambiguous semantics**: What does `BackdropMaterial.base.gradient` mean?
- **Documentation-only guardrails**: "gradient is ignored on backdrop" violates our standards
- **Still mutually exclusive**: Can't have Backdrop + Texture even with composition

If you find yourself needing composition to share fields, that's a signal the fields should be flat and orthogonal.

### Decision Framework

| Scenario | Structure | Example |
|----------|-----------|---------|
| Pick exactly one algorithm | Enum | BlurAlgorithm, TextAlign |
| Pick exactly one representation | Enum | Rotation3D, Dimension |
| Combine any features freely | Flat struct | Material, Style, Config |
| Enable/disable independent options | Flat struct with defaults | Material effects, CSS properties |

### Red Flags

Watch for these signals that you've chosen the wrong structure:

1. **"Users can't do X + Y together"** when X and Y are logically independent
2. **"Field Z is ignored when..."** requires documentation-only guardrails
3. **"We need a new variant for..."** every time features combine
4. **Reference implementations allow combinations you don't**

---

## API Review Checklist

Use this checklist when reviewing new or modified APIs:

### Error Handling
- [ ] All fallible operations return `Result<T, E>`, never panic
- [ ] Error types derive `Debug` and implement `std::error::Error`
- [ ] Error messages are actionable ("call X first" not just "invalid state")
- [ ] No silent failures (empty returns on error conditions)

### Builders
- [ ] Types with 3+ fields have `::new()` constructor
- [ ] Builder methods return `Self` for chaining
- [ ] Default values are sensible
- [ ] Both convenience and precise methods where appropriate

### Re-exports
- [ ] All public types added to `src/lib.rs` re-exports
- [ ] Feature-gated types use `#[cfg(feature = "...")]`

### Naming
- [ ] Type names are PascalCase, methods are snake_case
- [ ] Consistent with existing patterns
- [ ] No unclear abbreviations

### Documentation
- [ ] All public items have doc comments
- [ ] Examples compile (`cargo test --doc`)
- [ ] Error conditions documented

### Consistency
- [ ] Similar operations have similar signatures
- [ ] Related settings can be configured together
- [ ] Enums used instead of boolean flags where appropriate

### Structure Selection
- [ ] Reference implementations examined (CSS, platform compositors, dominant frameworks)
- [ ] No artificial mutual exclusivity blocking valid feature combinations
- [ ] Enums only used for genuinely exclusive choices (algorithms, representations)
- [ ] Flat structures used for orthogonal/composable features
- [ ] No "field X is ignored when Y" documentation-only guardrails

---

## PR Sign-off Template

```markdown
## API Standards Review

- [x] Error handling: All fallible operations return Result
- [x] Builders: Complex types have builder patterns
- [x] Re-exports: Public types exported from crate root
- [x] Naming: Consistent with conventions
- [x] Documentation: All public APIs documented with examples
- [x] Structure selection: No artificial constraints, reference implementations checked

Reviewed by: @username
```
