# Color API Safety Plan

Eliminate the footgun where `Color::from_rgb()` silently accepts sRGB gamma values in a linear-space struct, producing incorrect colors.

## Problem

`Color` stores linear sRGB internally (for GPU correctness). The API offers:

```rust
pub const fn from_rgb(r: f32, g: f32, b: f32) -> Self   // const, takes LINEAR
pub fn from_hex(hex: u32) -> Self                         // non-const, takes sRGB hex
```

`from_hex` does the right thing (sRGB → linear via `powf(2.4)`), but it's not `const`. So anyone writing `const` palette colors is forced into `from_rgb` — and the natural mistake is to pass gamma-space values:

```rust
// #6E6E73 → 110/255 = 0.431 — WRONG, this is gamma, not linear
const TEXT: Color = Color::from_rgb(0.431, 0.431, 0.451);

// Correct linear value for #6E6E73 is 0.156 — nearly 3x darker
```

This happened across the entire Frosted and Obsidian palettes in lumina-ui and likely in lumina-builder. The gamma/linear curve is aggressive in midtones — a gamma value of 0.5 becomes 0.214 in linear. Colors render significantly lighter than intended.

## Solution

Two complementary changes:

### 1. Make `from_hex` const

Add a `const fn` sRGB-to-linear approximation so `from_hex` can work in const context. This lets palette authors write:

```rust
const ACCENT: Color = Color::from_hex(0x007AFF);  // correct, readable, const
```

### 2. Rename `from_rgb` → `from_linear_rgb`

Make the color space explicit in the name. Nobody will accidentally pass gamma values to a function called `from_linear_rgb`.

---

## Part 1: Const `from_hex`

### The constraint

`srgb_to_linear` uses `powf(2.4)` which isn't `const fn` in stable Rust. We need a const-compatible approximation.

### Approach: polynomial approximation of `x^2.4`

The sRGB transfer function for values > 0.04045 is `((x + 0.055) / 1.055) ^ 2.4`. We can approximate `t^2.4` (where `t = (x + 0.055) / 1.055`) using a polynomial fitted to minimize max error over [0, 1].

A degree-4 minimax polynomial achieves < 0.001 max error over [0, 1]:

```rust
/// Attempt: approximate t^2.4 for t in [0, 1].
/// Using a polynomial fit: t^2 * (a + t * (b + t * c))
/// with coefficients tuned for minimax error.
const fn pow_2_4_approx(t: f32) -> f32 {
    // t^2.4 ≈ t^2 * t^0.4
    // Approximate t^0.4 with a polynomial in t over [0, 1]
    // Coefficients from minimax fit (Remez algorithm):
    let t2 = t * t;
    let t_0_4_approx = 0.0728 + t * (1.7488 + t * (-1.5630 + t * 0.7414));
    t2 * t_0_4_approx
}
```

However, polynomial approximation of `t^0.4` is challenging because the derivative is infinite at 0. A better approach is to use `t^2 * sqrt(sqrt(t))` — but `sqrt` isn't const either.

### Recommended approach: precomputed lookup table with linear interpolation

A 256-entry lookup table (one per possible u8 input value) is exact, const-compatible, and zero-cost:

```rust
const SRGB_TO_LINEAR_LUT: [f32; 256] = [
    0.0, 0.000303527, 0.000607054, 0.000910581, // ...
    // ... all 256 values precomputed at build time
];

pub const fn srgb_u8_to_linear(v: u8) -> f32 {
    SRGB_TO_LINEAR_LUT[v as usize]
}
```

Since `from_hex` takes a `u32` and extracts `u8` components, and `from_srgb_u8` takes `u8` components, the LUT approach is a perfect fit. No approximation error at all — it's exact for every possible input.

### Implementation

```rust
/// Precomputed sRGB-to-linear lookup table for u8 [0..255].
/// Each entry is srgb_to_linear(i / 255.0) computed at full f64 precision.
const SRGB_TO_LINEAR_LUT: [f32; 256] = [ /* 256 entries */ ];

/// Converts a single sRGB u8 component to linear space (const-compatible).
#[inline]
pub const fn srgb_u8_to_linear(v: u8) -> f32 {
    SRGB_TO_LINEAR_LUT[v as usize]
}

/// Creates an opaque color from a hex value (0xRRGGBB). Now const.
#[inline]
pub const fn from_hex(hex: u32) -> Self {
    let r = ((hex >> 16) & 0xFF) as u8;
    let g = ((hex >> 8) & 0xFF) as u8;
    let b = (hex & 0xFF) as u8;
    Self {
        r: srgb_u8_to_linear(r),
        g: srgb_u8_to_linear(g),
        b: srgb_u8_to_linear(b),
        a: 1.0,
    }
}

/// Creates a color from sRGB u8 components. Now const.
#[inline]
pub const fn from_srgb_u8(r: u8, g: u8, b: u8, a: u8) -> Self {
    Self {
        r: srgb_u8_to_linear(r),
        g: srgb_u8_to_linear(g),
        b: srgb_u8_to_linear(b),
        a: a as f32 / 255.0,  // NOTE: f32 division may not be const-stable
    }
}
```

**Const float division note**: `a as f32 / 255.0` requires const float arithmetic, which is stable as of Rust 1.82+. Verify the project's MSRV supports this. If not, alpha can use a second 256-entry LUT.

### LUT generation

Generate the 256-entry table with a build script or inline Python:

```python
def srgb_to_linear(s):
    s = s / 255.0
    if s <= 0.04045:
        return s / 12.92
    return ((s + 0.055) / 1.055) ** 2.4

entries = [f"{srgb_to_linear(i):.10f}" for i in range(256)]
```

The LUT adds 1 KB to the binary (256 * 4 bytes). Negligible.

### Keeping the old runtime path

The existing `srgb_to_linear` function (private, uses `powf`) can remain as an internal helper for any float-input paths. The LUT is only for the u8-input const path.

---

## Part 2: Rename `from_rgb` → `from_linear_rgb`

### Changes to `Color` API

| Before | After | Notes |
|--------|-------|-------|
| `from_rgb(r, g, b)` | `from_linear_rgb(r, g, b)` | Rename only |
| `from_rgba(r, g, b, a)` | `from_linear_rgba(r, g, b, a)` | Rename only |
| `new(r, g, b, a)` | `new(r, g, b, a)` | Keep — low-level constructor, name is neutral |

### Migration across the ecosystem

~926 call sites across 3 projects. The rename is mechanical — no semantic change.

| Project | Call sites | Strategy |
|---------|-----------|----------|
| lumina | ~617 | sed/replace in same repo |
| lumina-ui | ~162 | sed/replace, verify palette uses from_hex after conversion |
| lumina-builder | ~129 | sed/replace, convert palette to from_hex |

Steps per project:
1. Global replace `Color::from_rgb(` → `Color::from_linear_rgb(`
2. Global replace `Color::from_rgba(` → `Color::from_linear_rgba(`
3. Update imports if any (unlikely — these are inherent methods)
4. Compile and fix any missed sites
5. Convert `const` palette definitions from hand-linearized `from_linear_rgb` to `from_hex` where a hex comment exists

### lumina-ui palette cleanup

After both changes land, the lumina-ui palettes become:

```rust
// Before (fragile, error-prone)
pub const ACCENT: Color = Color::from_linear_rgb(0.0, 0.1946, 1.0); // #007AFF

// After (clear, readable, correct)
pub const ACCENT: Color = Color::from_hex(0x007AFF);
```

The hand-linearized values we just computed become unnecessary. Same for lumina-builder's theme.

---

## Implementation Order

### Phase 1: Add const LUT and const from_hex to lumina

1. Generate the 256-entry `SRGB_TO_LINEAR_LUT` array
2. Add `pub const fn srgb_u8_to_linear(v: u8) -> f32`
3. Make `from_hex` const using the LUT
4. Make `from_srgb_u8` const using the LUT
5. Add tests: verify LUT matches `srgb_to_linear()` for all 256 values
6. Add test: verify `const { Color::from_hex(0xFF0000) }` compiles and equals `Color::RED`

### Phase 2: Rename from_rgb → from_linear_rgb in lumina

1. Rename `from_rgb` → `from_linear_rgb` in `color.rs`
2. Rename `from_rgba` → `from_linear_rgba` in `color.rs`
3. Global replace across lumina src/, tests/, examples/
4. Compile, fix, run tests

### Phase 3: Migrate lumina-ui

1. Global replace `from_rgb` → `from_linear_rgb`, `from_rgba` → `from_linear_rgba`
2. Convert Frosted/Obsidian palette `const` values from hand-linearized `from_linear_rgb` to `from_hex`
3. Convert inline theme colors (e.g., thumb disabled color, menu bar bg) to `from_hex` where a hex value is known, or add `from_hex_alpha` if needed
4. Run all tests, verify contrast ratios are unchanged

### Phase 4: Migrate lumina-builder

1. Same rename + palette conversion as Phase 3
2. Verify visual output

### Phase 5: Documentation

1. Update lumina README code examples
2. Update lumina-ui THEME_SPECIFICATION.md examples
3. Update any other docs that reference `from_rgb`

---

## New API Summary (post-migration)

```rust
impl Color {
    // === Const constructors ===
    pub const fn new(r: f32, g: f32, b: f32, a: f32) -> Self;
    pub const fn from_linear_rgb(r: f32, g: f32, b: f32) -> Self;
    pub const fn from_linear_rgba(r: f32, g: f32, b: f32, a: f32) -> Self;
    pub const fn from_hex(hex: u32) -> Self;           // NEW: now const
    pub const fn from_srgb_u8(r: u8, g: u8, b: u8, a: u8) -> Self;  // NEW: now const
    pub const fn with_alpha(self, a: f32) -> Self;

    // === Runtime methods ===
    pub fn lerp(self, other: Color, t: f32) -> Color;
}

/// Public helper for custom const sRGB conversion.
pub const fn srgb_u8_to_linear(v: u8) -> f32;
```

The happy path for theme authors becomes `from_hex` — const, readable, correct. `from_linear_rgb` exists for computed colors and math results where you're already in linear space.

---

## Resolved Questions

1. **`from_hex_alpha(hex: u32, alpha: f32)` — Not needed.** Since both `from_hex` (after the LUT change) and `with_alpha` are `const fn`, the chaining pattern `Color::from_hex(0xRRGGBB).with_alpha(0.5)` works in const context. This is already the pattern shown in the README. Adding `from_hex_alpha` would create two ways to do the same thing — one obvious way is better ergonomics than two equivalent ways.

2. **MSRV — No issue.** The project's MSRV is **1.88** (see `Cargo.toml` `rust-version`). Const float arithmetic (basic `+`, `-`, `*`, `/`) stabilized in Rust 1.82. Since 1.88 > 1.82, `a as f32 / 255.0` works in const context. No alpha LUT needed — `from_srgb_u8` can use direct division.

3. **`srgb_u8_to_linear` — Make it `pub`.** It's a zero-cost LUT lookup, useful for downstream crates (lumina-ui, lumina-builder) doing their own const sRGB conversions, and aligns with Lumina's role as a compositor foundation. No downside to exposing it.
