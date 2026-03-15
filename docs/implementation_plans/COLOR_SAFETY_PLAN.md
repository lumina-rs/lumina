# Color Safety Implementation Plan

> **Status:** NOT STARTED
>
> **Problem:** The primary `Color` constructors (`new()`, `from_linear_rgb()`) operate in linear space, but 99% of developers think in sRGB. A naive Lumina user will write `Color::new(0.5, 0.3, 0.8, 1.0)` with values from Figma/a color picker and get wrong colors silently.
>
> **Solution:** Make sRGB the primary interface. Linear constructors remain available but require explicit naming.

---

## Problem Analysis

### Current API

| Constructor | Color Space | `const`? | Usage |
|---|---|---|---|
| `Color::new(r, g, b, a)` | Linear | Yes | **738** occurrences, 54 files |
| `Color::from_linear_rgb(r, g, b)` | Linear | Yes | **635** occurrences, 57 files |
| `Color::from_linear_rgba(r, g, b, a)` | Linear | Yes | Alias of `new()` |
| `Color::from_hex(0xRRGGBB)` | sRGB | Yes | 67 occurrences, 11 files |
| `Color::from_srgb_u8(r, g, b, a)` | sRGB | Yes | 2 occurrences, 1 file |

The unsafe linear paths account for **95%** of all color construction. The safe sRGB paths are barely discovered.

### Why This Matters

- **Color pickers, design tools, CSS, hex codes** — all sRGB. A developer writing `Color::new(0.5, 0.3, 0.8, 1.0)` almost certainly means sRGB 0.5, not linear 0.5 (which is sRGB ~0.74).
- **Linear values below 0.04045/12.92 ≈ 0.003** are identical in both spaces, so pure black works. And 0.0/1.0 boundary values are identical. But everything in between is wrong by a gamma curve.
- **The error is silent.** Colors look "close enough" to not trigger investigation, but skin tones shift, brand colors drift, and gradients look muddy.

---

## Design

### Principle: sRGB In, Linear Out

The `Color` struct **stays linear internally** — correct for GPU blending, interpolation, HDR, and compositing math. But the primary constructors speak sRGB, converting at the boundary.

### New API

#### Primary constructors (sRGB — what most users should reach for)

```rust
/// Opaque color from hex. The recommended way to define palette colors.
/// Converts from sRGB to linear automatically.
///
/// ```
/// const ACCENT: Color = Color::hex(0x007AFF);
/// const TINT: Color = Color::hex(0x007AFF).with_alpha(0.5);
/// ```
pub const fn hex(value: u32) -> Self;

/// Opaque color from sRGB u8 components (0–255).
/// The type signature makes the color space unambiguous — u8 is always sRGB.
///
/// ```
/// const GRAY: Color = Color::rgb(128, 128, 128);
/// ```
pub const fn rgb(r: u8, g: u8, b: u8) -> Self;

/// Color from sRGB u8 components with alpha (0–255).
///
/// ```
/// const OVERLAY: Color = Color::rgba(0, 0, 0, 128); // 50% black
/// ```
pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self;

/// Opaque color from sRGB float components (0.0–1.0).
/// For values from design tools that normalize to 0–1.
///
/// Not `const` — requires sRGB transfer function (powf).
pub fn srgb(r: f32, g: f32, b: f32) -> Self;

/// Color from sRGB float components with alpha (0.0–1.0).
/// Alpha is linear (not gamma-encoded), consistent with CSS/design tools.
///
/// Not `const` — requires sRGB transfer function (powf).
pub fn srgba(r: f32, g: f32, b: f32, a: f32) -> Self;
```

#### Secondary constructors (linear — for compositors, shaders, math)

```rust
/// Color from linear sRGB components.
/// Use this when you genuinely have linear values (e.g., from GPU readback,
/// physical light calculations, or interpolated results).
pub const fn linear(r: f32, g: f32, b: f32, a: f32) -> Self;

/// Opaque color from linear sRGB components.
pub const fn linear_rgb(r: f32, g: f32, b: f32) -> Self;
```

#### Removed

| Removed | Replacement | Reason |
|---|---|---|
| `Color::new(r, g, b, a)` | `Color::linear(r, g, b, a)` | Ambiguous name, linear behavior |
| `Color::from_linear_rgba(r, g, b, a)` | `Color::linear(r, g, b, a)` | Redundant |
| `Color::from_linear_rgb(r, g, b)` | `Color::linear_rgb(r, g, b)` | Shorter, consistent naming |
| `Color::from_hex(hex)` | `Color::hex(hex)` | Shorter, still the best path |
| `Color::from_srgb_u8(r, g, b, a)` | `Color::rgba(r, g, b, a)` | `u8` already implies sRGB |
| `From<[f32; 4]> for Color` | `Color::from_linear_array([f32; 4])` | `From` impl is ambiguous — which color space? |

#### Unchanged

- **Named constants** (`RED`, `WHITE`, `BLACK`, `GREEN`, `BLUE`, `TRANSPARENT`) — boundary values (0.0 and 1.0) are identical in sRGB and linear. These remain correct.
- **`with_alpha()`** — operates on internal linear representation, correct as-is.
- **`lerp()`** — linear interpolation in linear space is physically correct.
- **`From<Color> for [f32; 4]`** — extracting linear components is unambiguous (the struct *is* linear).

### Design Decisions

| Decision | Choice | Rationale |
|---|---|---|
| Internal representation | Linear sRGB | Correct for GPU blending, lerp, HDR. Industry standard. |
| Default constructors | sRGB | 99% of color values come from sRGB sources (design tools, hex codes, CSS). |
| `rgb()`/`rgba()` parameter type | `u8` | u8 is *always* sRGB — no ambiguity possible. The type system enforces correctness. |
| `srgb()`/`srgba()` as non-const | Accept it | `powf` isn't const-stable. `rgb()`/`rgba()` (u8, LUT-based) cover the const case. |
| Remove `From<[f32; 4]>` | Yes | Ambiguous color space on a bare array. Replace with named method. |
| Keep `linear()`/`linear_rgb()` | Yes | Compositor internals, GPU readback, and advanced users genuinely need linear constructors. |

### Why u8 for the Default Constructor

A float like `0.5` is ambiguous — is it sRGB or linear? A `u8` like `128` is *always* sRGB. Nobody stores linear light values in 8-bit integers. By making the "easy" constructor take `u8`, the type system eliminates the entire class of color space confusion at zero runtime cost (LUT lookup).

For the less common case of normalized sRGB floats (0.0–1.0), `srgb()` and `srgba()` are available with explicit naming.

---

## Implementation

### Phase 1: Add New Constructors (non-breaking)

**File:** `src/api/color.rs`

Add the new constructors alongside the existing ones:

```rust
impl Color {
    // --- Primary: sRGB constructors ---

    pub const fn hex(value: u32) -> Self {
        // Same implementation as current from_hex
        let r = ((value >> 16) & 0xFF) as u8;
        let g = ((value >> 8) & 0xFF) as u8;
        let b = (value & 0xFF) as u8;
        Self {
            r: srgb_u8_to_linear(r),
            g: srgb_u8_to_linear(g),
            b: srgb_u8_to_linear(b),
            a: 1.0,
        }
    }

    pub const fn rgb(r: u8, g: u8, b: u8) -> Self {
        Self {
            r: srgb_u8_to_linear(r),
            g: srgb_u8_to_linear(g),
            b: srgb_u8_to_linear(b),
            a: 1.0,
        }
    }

    pub const fn rgba(r: u8, g: u8, b: u8, a: u8) -> Self {
        Self {
            r: srgb_u8_to_linear(r),
            g: srgb_u8_to_linear(g),
            b: srgb_u8_to_linear(b),
            a: a as f32 / 255.0,
        }
    }

    pub fn srgb(r: f32, g: f32, b: f32) -> Self {
        Self {
            r: srgb_f32_to_linear(r),
            g: srgb_f32_to_linear(g),
            b: srgb_f32_to_linear(b),
            a: 1.0,
        }
    }

    pub fn srgba(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self {
            r: srgb_f32_to_linear(r),
            g: srgb_f32_to_linear(g),
            b: srgb_f32_to_linear(b),
            a,  // alpha is linear
        }
    }

    // --- Secondary: linear constructors ---

    pub const fn linear(r: f32, g: f32, b: f32, a: f32) -> Self {
        Self { r, g, b, a }
    }

    pub const fn linear_rgb(r: f32, g: f32, b: f32) -> Self {
        Self { r, g, b, a: 1.0 }
    }

    pub fn from_linear_array(rgba: [f32; 4]) -> Self {
        Self { r: rgba[0], g: rgba[1], b: rgba[2], a: rgba[3] }
    }
}

/// sRGB float (0.0–1.0) to linear conversion.
/// Follows IEC 61966-2-1 standard.
fn srgb_f32_to_linear(s: f32) -> f32 {
    if s <= 0.04045 {
        s / 12.92
    } else {
        ((s + 0.055) / 1.055).powf(2.4)
    }
}
```

Add tests for the new constructors.

**Estimated effort:** 1 hour

### Phase 2: Migrate Internal Code

Mechanical renames of internal/backend code where linear is intentional:

| Pattern | Replacement | Scope |
|---|---|---|
| `Color::new(r, g, b, a)` | `Color::linear(r, g, b, a)` | `src/backend/`, `src/compositor/`, `src/layout/`, `src/engine/` |
| `Color::from_linear_rgb(r, g, b)` | `Color::linear_rgb(r, g, b)` | Same directories |
| `Color::from_linear_rgba(r, g, b, a)` | `Color::linear(r, g, b, a)` | Same directories |
| `Color::from_hex(hex)` | `Color::hex(hex)` | Everywhere |
| `Color::from_srgb_u8(r, g, b, a)` | `Color::rgba(r, g, b, a)` | Everywhere |

These are safe mechanical renames — the behavior is identical.

**Estimated effort:** 2–3 hours (mostly find-and-replace, verify each file compiles)

### Phase 3: Migrate Examples (audit required)

Examples need a case-by-case audit. For each `Color::new()` / `Color::from_linear_rgb()` call:

1. **Are the values 0.0 or 1.0?** → `Color::linear()` or a named constant. (Identical in both spaces.)
2. **Do the values look like they came from a design tool?** (e.g., `0.2, 0.4, 0.6`, nice round numbers in sRGB) → `Color::srgb()` or convert to u8 and use `Color::rgb()`.
3. **Are the values computed/interpolated?** → `Color::linear()`. Already in linear space from math.
4. **Are they hex values?** → Already using `from_hex()`, rename to `hex()`.

Most example colors are hardcoded sRGB-looking values and should migrate to `Color::srgb()` or `Color::rgb()`. This will cause **visible color changes** in examples (they'll now be correct).

**Files to audit:**

- `examples/basics/` (3 files, ~38 occurrences)
- `examples/effects/` (10 files, ~89 occurrences)
- `examples/integration/` (4 files, ~42 occurrences)
- `examples/materials/` (7 files, ~133 occurrences)
- `examples/performance/` (5 files, ~38 occurrences)
- `examples/text/` (7 files, ~93 occurrences)
- `examples/state/` (2 files, ~41 occurrences)
- `examples/shapes/` (1 file, ~73 occurrences)
- `examples/layout/` (2 files, ~23 occurrences)
- `examples/accessibility/` (1 file, ~6 occurrences)

**Estimated effort:** 4–6 hours (audit + golden test updates)

### Phase 4: Migrate Tests

Same audit as examples. Visual/golden tests will need baseline updates since corrected colors will change pixel output.

```bash
# After migration, update golden baselines:
UPDATE_GOLDEN=1 cargo test --features testing -- --ignored
```

Visually inspect every updated golden image to confirm the new colors look *more correct* than before.

**Estimated effort:** 2–3 hours

### Phase 5: Remove Old API

Once all call sites are migrated:

1. Delete `Color::new()`, `Color::from_linear_rgb()`, `Color::from_linear_rgba()`, `Color::from_hex()`, `Color::from_srgb_u8()`
2. Remove `From<[f32; 4]> for Color` (replaced by `from_linear_array()`)
3. Keep `From<Color> for [f32; 4]` (extracting linear values is unambiguous)

**Estimated effort:** 30 minutes

### Phase 6: Documentation

Update doc comments and examples throughout the crate to use the new API. Ensure:

- Rustdoc for `Color` leads with `hex()`, `rgb()`, `rgba()` as the primary constructors
- `linear()`/`linear_rgb()` are documented as "advanced — for GPU/compositor use"
- The module-level doc for `color.rs` explains the sRGB-in/linear-out design

**Estimated effort:** 1 hour

---

## Migration Checklist

- [ ] Phase 1: Add new constructors + `srgb_f32_to_linear` helper + tests
- [ ] Phase 2: Migrate `src/` internal code (mechanical rename)
- [ ] Phase 3: Audit and migrate `examples/` (color corrections)
- [ ] Phase 4: Audit and migrate `tests/` + update golden baselines
- [ ] Phase 5: Remove old constructors
- [ ] Phase 6: Update documentation

---

## Risk Assessment

| Risk | Likelihood | Mitigation |
|---|---|---|
| Example colors look different after migration | **Certain** | Expected — they'll be *more correct*. Visual inspection of golden tests confirms. |
| Internal code accidentally migrated to sRGB | Low | Phase 2 is mechanical rename only (same behavior). Audit flags in Phase 3+ are for color *values*, not call patterns. |
| Breaking downstream users | N/A | Pre-1.0, breaking changes are free per project policy. |
| Performance regression from `srgb()` using `powf` | Negligible | Color construction is not hot-path. The `const` u8 paths (`rgb()`, `rgba()`, `hex()`) cover the common case with zero overhead (LUT). |
