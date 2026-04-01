# MSRV Upgrade Plan: 1.88 -> 1.94

> **Status:** PROPOSED
>
> **Problem:** The declared MSRV is 1.88, but cosmic-text 0.18.2 already requires 1.89 — making the declared MSRV a lie. Beyond that, Rust 1.89-1.94 stabilized APIs that directly benefit Lumina's text handling, math/physics, GPU buffer management, and code clarity.
>
> **Solution:** Bump `rust-version` to 1.94 (current stable) and adopt the new APIs where they improve the codebase.

---

## Dependency Floor

The actual MSRV floor is already dictated by our dependencies:

| Crate | Requires |
|-------|----------|
| cosmic-text 0.18.2 | 1.89 |
| wgpu 29.0 | 1.87 |
| image 0.25.9 | 1.85 |
| accesskit 0.24.0 | 1.85 |

We are pre-1.0 with no downstream consumers pinned to an older toolchain. There is no reason to hold back.

## Step 0: Bump MSRV and Verify — COMPLETE

**Files:** `Cargo.toml`, `src/backend/materials.rs`

Changed `rust-version = "1.88"` to `rust-version = "1.94"`. Fixed one new clippy lint (`manual_is_multiple_of` in `materials.rs:490`). Clean compile, 2989 tests pass, zero new rustc warnings.

---

## Step 1: `array_windows` — Cleaner Sliding-Window Iteration

**Version required:** 1.94
**Risk:** None (test code only, mechanical replacement)

`<[T]>::array_windows::<N>()` returns `&[T; N]` instead of `&[T]`, enabling destructuring instead of indexing.

### Call Sites (8 total)

**`src/layout/lis.rs`** (5 sites — lines 81, 116, 127, 171, 177):

```rust
// Before:
for w in result.windows(2) {
    assert!(w[0] < w[1]);
}

// After:
for [a, b] in result.array_windows() {
    assert!(a < b);
}
```

```rust
// Before:
for w in result.windows(2) {
    assert!(arr[w[0]] < arr[w[1]]);
}

// After:
for &[a, b] in result.array_windows() {
    assert!(arr[a] < arr[b]);
}
```

```rust
// Before (proptest):
for window in result.windows(2) {
    prop_assert!(window[0] < window[1],
        "Indices not strictly increasing: {} >= {}", window[0], window[1]);
}

// After:
for &[a, b] in result.array_windows() {
    prop_assert!(a < b,
        "Indices not strictly increasing: {} >= {}", a, b);
}
```

**`src/compositor/texture_batching.rs`** (line 336):

```rust
// Before:
for window in batches.windows(2) {
    assert_eq!(window[0].end, window[1].start);
}

// After:
for [a, b] in batches.array_windows() {
    assert_eq!(a.end, b.start);
}
```

**`src/compositor/render/text.rs`** (lines 1343, 1345):

```rust
// Before:
let original_order: Vec<bool> = values.windows(2).map(|w| w[0] < w[1]).collect();

// After:
let original_order: Vec<bool> = values.array_windows().map(|[a, b]| a < b).collect();
```

---

## Step 2: Text Boundary Safety with `ceil_char_boundary` / `floor_char_boundary`

**Version required:** 1.91
**Risk:** Low — adds safety where assumptions are currently implicit

`str::ceil_char_boundary(i)` rounds up to the nearest valid UTF-8 boundary. `floor_char_boundary(i)` rounds down. These replace manual scanning and make byte-offset clamping safe.

### 2a. Cursor clamping in text renderer

**`src/text/renderer.rs`** (lines ~1916, ~1951) — preedit insertion:

```rust
// Before:
let cursor = cursor.min(text.len());
display_text.push_str(&text[..cursor]);

// After:
let cursor = text.floor_char_boundary(cursor.min(text.len()));
display_text.push_str(&text[..cursor]);
```

The current code clamps to `text.len()` but doesn't guarantee the result is a char boundary. For ASCII-only text this is fine; for CJK/emoji input via IME, it's a latent panic.

### 2b. Line boundary search

**`src/text/selection.rs`** (lines 124-147) — `find_line_boundaries()`:

The function searches backwards byte-by-byte for `\n`. When called with a byte index that isn't a char boundary, the subsequent `&text[start..end]` could panic. Adding `floor_char_boundary` / `ceil_char_boundary` as guards makes the function robust:

```rust
// Before:
let start = /* byte-level search backward */;
let end = /* byte-level search forward */;

// After — validate before slicing:
let start = text.floor_char_boundary(start);
let end = text.ceil_char_boundary(end);
```

### 2c. Paragraph boundary search

**`src/text/selection.rs`** (lines 153-182) — `find_paragraph_boundaries()`:

Same pattern as 2b — byte-level search using `bytes[start - 1]`, `bytes[start - 2]`, etc. Adding boundary validation prevents issues with multi-byte characters at paragraph edges.

### 2d. Audit all `text[byte_pos..]` slicing

Review every `&text[pos..]` and `&text[..pos]` in `src/text/` where `pos` comes from arithmetic (not from `grapheme_at()` / `next_grapheme()` / `prev_grapheme()`). Add `floor_char_boundary`/`ceil_char_boundary` where the position could land mid-character.

Key files to audit:
- `src/text/commands.rs` — `InsertText::apply()` (line 114), `DeleteText::apply()` (line 199), `ReplaceSelection::apply()` (line 296)
- `src/text/clipboard.rs` — `insert_text()` (line 225), `delete_selection()` (line 241)
- `src/text/field.rs` — `delete_backward()` (line 429), `delete_forward()` (line 467), preedit display (line 271)

---

## Step 3: Const Float Math in `math/`

**Version required:** 1.90 (floor/ceil/trunc/round), 1.94 (mul_add)
**Risk:** None — changes runtime functions to const, no behavioral change

### 3a. Blur kernel weights

**`src/math/blur.rs`** (lines 18-45):

`calculate_gaussian_weights` uses `ceil()`. With const `ceil()`, a future `const fn` version could precompute standard kernel sizes at compile time. However, `sqrt()` and `exp()` are NOT const as of 1.94 (blocked on rust-lang/rust#57241), so the full function cannot become `const fn` yet.

**Actionable now:** Extract the radius calculation into a `const fn`:

```rust
/// Compute the kernel radius for a given sigma. Const as of Rust 1.90.
pub const fn gaussian_radius(sigma: f32) -> usize {
    if sigma <= 0.0 { return 0; }
    (sigma * 3.0).ceil() as usize
}
```

### 3b. Precomputed constants with `mul_add`

**`src/math/timing.rs`**, **`src/math/spring.rs`**, and other math modules:

Scan for patterns like `a * b + c` in const contexts that could use `f32::mul_add()` for better precision. The FMA operation `a.mul_add(b, c)` computes `(a * b) + c` with a single rounding step instead of two. Most relevant in:

- Spring physics coefficient computation
- Cubic bezier evaluation
- Interpolation math

This is a precision win, not a performance win on most hardware (FMA is already used by LLVM when profitable). Apply selectively where the extra precision matters.

### 3c. Color: `powf` is NOT const

**`src/api/color.rs`** — `srgb_f32_to_linear()` uses `powf(2.4)`, which is NOT const in Rust 1.94 and has no const stabilization on the horizon. The existing precomputed LUT for u8 inputs is the correct approach. No change needed here.

---

## Step 4: `fmt::from_fn` for Ad-Hoc Display

**Version required:** 1.93
**Risk:** None — ergonomic improvement only

`std::fmt::from_fn(|f| write!(f, ...))` creates a `Display` impl from a closure, eliminating boilerplate wrapper types or trivial `impl Display` blocks.

### Candidates

**`src/memory/pool.rs:17-19`** — `BufferFullError`:

If the `Display` impl is trivial (single `write!`), and the type is only displayed for errors, `from_fn` could replace it. However, since `BufferFullError` is a named type used with `thiserror`, the existing `impl Display` is appropriate and should stay.

**Verdict:** Review each trivial Display impl, but don't force this. The main value of `fmt::from_fn` is in ad-hoc formatting within function bodies — e.g., building a display string for logging without defining a wrapper type. Apply opportunistically when writing new code, not as a retrofit.

---

## Step 5: Slice-to-Array Conversions

**Version required:** 1.93
**Risk:** Low — replaces manual indexing with typed access

`<[T]>::as_array::<N>()` converts `&[T]` to `Option<&[T; N]>`. This replaces patterns where we manually index known-length slices.

### 5a. Clip rect construction (most impactful)

**`src/backend/pipelines/material.rs`** (lines 1038, 1121, 1212, 1301 — 4 occurrences):

```rust
// Before:
uniforms.clip_rect = [rect[0] as f32, rect[1] as f32, rect[2] as f32, rect[3] as f32];

// After:
// Note: as_array won't help here because we also need the u32->f32 cast.
// This pattern stays as-is unless we introduce a helper.
```

**On reflection:** The `as_array` API converts `&[T]` to `&[T; N]` — same element type. The clip rect pattern involves a type conversion (`u32` to `f32`), not just a length assertion. `as_array` doesn't help here. Skip.

### 5b. Byte deserialization in tests

**`src/backend/pipelines/sdf.rs`** (lines ~1433-1434):

```rust
// Before:
let offset_x = f32::from_le_bytes([bytes[24], bytes[25], bytes[26], bytes[27]]);

// After:
let offset_x = f32::from_le_bytes(*bytes[24..28].as_array::<4>().unwrap());
```

This is cleaner but only in test code. Low priority.

### 5c. Half-float deserialization in tests

**`src/backend/textures.rs`** (lines ~2556-2558):

```rust
// Before:
let r = half::f16::from_le_bytes([bytes[0], bytes[1]]).to_f32();

// After:
let r = half::f16::from_le_bytes(*bytes[0..2].as_array::<2>().unwrap()).to_f32();
```

Same — test code only, low priority.

**Verdict:** `as_array` is most valuable in new code. For existing code, only retrofit where it meaningfully reduces error surface (not in tests where the length is obviously correct).

---

## Step 6: Other Small Wins

### 6a. `Result::flatten()` (1.89)

Scan for `.map(...).flatten()` or nested `Result<Result<T, E>, E>` patterns. Currently only 4 `.flatten()` calls exist (on iterators, not Results). No immediate application, but available for new code.

### 6b. `BTreeMap::extract_if()` (1.91)

Useful for cache eviction. Scan `src/compositor/state.rs`, `src/tools/style_cache.rs`, and `src/text/renderer.rs` for patterns that iterate + collect keys + remove. Replace with `extract_if` where found.

### 6c. `core::array::repeat()` (1.91)

Replaces `[value; N]` where `value` isn't `Copy` (requires `Clone`). Niche, but scan for `[Default::default(); N]` or manual array construction.

### 6d. `Duration::from_mins()` / `from_hours()` (1.91)

Scan for `Duration::from_secs(60 * N)` or `Duration::from_secs(3600 * N)`. Replace with the clearer constructor.

### 6e. `Box::new_zeroed()` (1.92)

Scan for `vec![0u8; N].into_boxed_slice()` or similar zero-init patterns in GPU buffer setup. Replace with `Box::new_zeroed_slice(N)` where the intent is zero-initialization.

### 6f. `LazyCell::get()` / `LazyLock::get()` (1.94)

Non-forcing access to lazy values. Scan for `LazyCell`/`LazyLock` usage where we check initialization state.

---

## Execution Order

| Step | Scope | Effort | Value |
|------|-------|--------|-------|
| 0. Bump MSRV, fix warnings | 1 file + lint fixes | Small | Prerequisite |
| 1. `array_windows` | 8 call sites, 3 files | Small | Code clarity |
| 2. Text boundary safety | ~15 call sites, 5 files | Medium | Correctness (latent panics) |
| 3. Const float math | 2-3 functions in `math/` | Small | Precision + compile-time eval |
| 4. `fmt::from_fn` | Opportunistic | Tiny | Future code only |
| 5. Slice-to-array | ~3 test sites | Tiny | Low value, skip for now |
| 6. Small wins | Scattered | Small | Incremental quality |

**Recommended order:** 0 -> 1 -> 2 -> 3 -> 6b -> rest as encountered.

Steps 1 and 3 are mechanical and risk-free. Step 2 is the most impactful — it addresses real correctness gaps in text handling that `ceil_char_boundary`/`floor_char_boundary` were designed for.

---

## What We Do NOT Get (Yet)

These are commonly anticipated but **not available** as of Rust 1.94:

| Feature | Status | Tracking |
|---------|--------|----------|
| Const `f32::powf/sqrt/sin/cos/exp` | Unstable, blocked on determinism | rust-lang/rust#57241 |
| `impl Trait` in trait definitions | Stabilized in 1.75 (RPITIT), but `async fn in trait` without boxing still limited | |
| `gen` blocks / generators | Unstable | |
| `yield` / coroutines | Unstable | |

The sRGB `powf(2.4)` in `Color::srgb()` cannot become const until `powf` is stabilized as const. The existing LUT is the correct workaround.
