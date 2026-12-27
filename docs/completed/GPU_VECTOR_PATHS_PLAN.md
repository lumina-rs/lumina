# GPU Vector Paths Implementation Plan (`0.3.5`)

> **Status:** Completed on `feat/gpu-vector-paths` (2026-12-27)
> **Target Release:** `lumina-engine 0.3.5` + `lumina-ui 0.3.x` (strictly SemVer-additive)
> **Related:** [PATH_GENERALITY.md](../analyses/PATH_GENERALITY.md), [LIMITS.md](../reference/LIMITS.md), [SVG_IMAGE_AT_SIZE.md](../reference/SVG_IMAGE_AT_SIZE.md)

---

## 1. Goal, Scope & Architectural Boundary

Add first-class, resolution-independent **GPU vector paths** (`Shape::Path`) to Lumina's analytic SDF compositor: closed multi-contour/holed fills (`NonZero` / `EvenOdd`), open and closed curved strokes with uniform logical-pixel width, caps, joins, and arc-length dashes, and SVG `d="..."` path parsing for CSS `clip-path: path(...)` parity.

### What Ships Here (Near Tier — Native to Lumina)

- **Analytic quadratic-Bézier SDF & exact winding** evaluated in `sdf.wgsl` and `material.wgsl` via the existing `PolygonBuffer` storage tables (`SHAPE_PATH = 6`).
- Full composition through Lumina's single `Shape` chokepoint: fills, gradients, borders, analytic drop shadows, `clip_shape` (`clip-path: path(...)`), `alpha_mask`, and `BackdropRegion` / Liquid Glass refraction & blur—all using the existing 3×3 pixel-coverage estimator.
- Zero new bind groups, zero change to the 140-byte `QuadInstance` / 68-byte `CompactInstance`, zero C dependencies, `unsafe_code = "forbid"`, and full `wasm32-unknown-unknown` / WebGPU / GLES compatibility.

### Explicit Non-Goals (Far Tier Boundary)

- **No sparse-strip / tile-binned 2D rasterizer inside `lumina`.** Far-Tier rendering (5,000+ segment dynamic SVG documents, Lottie rigs, GIS maps, dense scientific canvases) requires a separate coverage-only rendering engine that cannot compose analytically with SDF shadows/glass and duplicates Linebender's `vello_common`/`vello_hybrid`.
- Heavy static SVGs continue to use `View::svg_image` (`resvg` cached at exact physical pixel size); heavy dynamic 2D scenes compose via `foreign_viewport` / `GpuCanvas` on the shared `wgpu::Device`.
- Keeping `VectorPath` opaque ensures a future opt-in strip lane could accelerate large paths behind the same `Shape::Path` API with zero caller breakage.

---

## 2. User-Workflows-First Gate

1. **Consumer tiers:**
   - `lumina-engine`: `VectorPath`, `VectorPathBuilder`, `FillRule`, `PathStroke`, `PathError`, `Shape::Path`, `Shape::path(...)`, `Shape::stroked_path(...)`, `ClipShape::Path`.
   - `lumina-ui`: re-exports in `lumina_ui::prelude` / `lumina_ui::shape` so widget authors can build custom icons, sparklines, curved dividers, badges, and animated silhouettes directly.
   - `lumina-builder`: compatible out of the box via `lumina` re-exports; SVG path inspector UI can layer on additively without engine changes.
   - `wasm32` / WebGPU: identical WGSL + Rust lowering, verified by headless Chrome WGSL uniformity validation (`tests/wgsl_web_validation.rs`).
   - CI / Headless / MCP: renders identically in `HeadlessContext`, `AppLoop --snap`, and `scripts/review_renders.sh`.
2. **Coexistence:** Zero impact on existing `Shape` variants (`RoundedRect`, `Ellipse`, `Line`, `Arc`, `Polygon`, `Polyline`) or `View::svg_image`. Callers using `Shape::Polygon` or `Shape::Polyline` see zero behavior or performance change.
3. **Zero-config defaults & ergonomics:**
   - Default `FillRule::NonZero`, default stroke `width = 1.0`, `CapStyle::Round`, `JoinStyle::Round`, `miter_limit = POLYLINE_MITER_LIMIT` (`4.0`).
   - Normalized `[0, 1]²` element coordinates matching `Shape::Polygon` and `Shape::Polyline`, plus a `VectorPath::from_svg_d_in_viewbox(d, viewbox)` helper so real SVG `d` strings (e.g. `24×24` icon paths or `clip-path: path(...)` pixel paths) don't force callers to hand-normalize coordinates.
4. **Operational loops:** Deterministic `f32` CPU mirrors in `math::sdf` let tests, hit-testing, and visual reftests verify geometry without GPU readback; identical paths intern into a single `PolygonBuffer` row and vertex run.
5. **First-person live feel:** Morphing paths animate at 120 fps by rebuilding only the small `VectorPath` segment slice (zero `resvg` CPU rasterization, zero texture allocation or LRU churn, smooth live resize and pinch-zoom).

---

## 3. SemVer Compatibility Check (`0.3.5` Additive)

Verified against `main` (`v0.3.4`):

- `Shape` (`src/api/shape.rs`) is `#[non_exhaustive]` → adding `Shape::Path(Box<VectorPath>)` is non-breaking.
- `ClipShape` (`src/compositor/backdrop.rs`) is `#[non_exhaustive]` → adding `ClipShape::Path { id: u32 }` is non-breaking.
- `QuadInstance::FLAG_SHAPE_MASK` (`src/backend/buffers.rs`) is `0xFF`; discriminants `0..=5` are used → `6` (`SHAPE_PATH`) is free.
- `PolygonRecord` (`src/backend/polygon_buffer.rs`) is `pub(crate)` → its field interpretation for `shape_type == 6` is internal.
- All new public enums/structs (`FillRule`, `PathStroke`, `PathError`) will carry `#[non_exhaustive]` where extensible, and `VectorPath` fields remain private behind accessors.
- Gate before release: `cargo semver-checks` clean against `0.3.4`.

---

## 4. Public API Design

### 4.1 Core Types (`src/api/path.rs`, re-exported from `api` and crate root)

```rust
/// Winding rule used to determine the interior of a filled [`VectorPath`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum FillRule {
    /// Non-zero winding rule (SVG/CSS default).
    #[default]
    NonZero,
    /// Even-odd parity rule (alternating inside/outside per crossing).
    EvenOdd,
}

/// Stroke style for an open or closed [`VectorPath`].
#[derive(Debug, Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct PathStroke {
    /// Stroke width in logical pixels (scales with DPI like `Shape::Polyline`).
    pub width: f32,
    /// Endpoint cap style for open contours.
    pub cap: CapStyle,
    /// Corner join style between consecutive segments.
    pub join: JoinStyle,
    /// Maximum miter-length-to-half-width ratio before beveling (default: `4.0`).
    pub miter_limit: f32,
}

/// Error returned when constructing or parsing a [`VectorPath`].
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[non_exhaustive]
pub enum PathError {
    /// Path contains zero drawable segments.
    #[error("vector path contains no drawable segments")]
    Empty,
    /// A coordinate or parameter is non-finite (`NaN` or `±Inf`).
    #[error("vector path contains non-finite coordinate or parameter")]
    NonFinite,
    /// Viewbox width or height is non-positive or non-finite.
    #[error("vector path viewbox must have finite positive dimensions")]
    InvalidViewBox,
    /// Stroke width or miter limit is invalid.
    #[error("invalid path stroke parameter: {0}")]
    InvalidStroke(&'static str),
    /// SVG `d` path syntax error at byte offset.
    #[error("invalid SVG path data at byte {offset}: {message}")]
    InvalidSvgPath { offset: usize, message: &'static str },
    /// Lowered quadratic segment count exceeds the analytical path budget.
    #[error("vector path lowered to {segments} segments, exceeding maximum {max}")]
    TooManySegments { segments: usize, max: usize },
}
```

### 4.2 `VectorPath` & `VectorPathBuilder`

- `VectorPath` stores lowered normalized `[0, 1]²` quadratic/line segments (`Arc<[PathSegment]>`), mode (`PathMode::Fill(FillRule)` vs `PathMode::Stroke(PathStroke)`), and precomputed normalized AABB `[min_x, min_y, max_x, max_y]`.
- `Box<VectorPath>` inside `Shape::Path` keeps `Shape`, `Style`, and `View` compact on the stack (preserving `view_and_style_stay_compact`).
- Builder methods (all return `&mut Self` for ergonomic chaining, consuming `.build_fill(FillRule)` / `.build_stroke(PathStroke)`):
  - `VectorPathBuilder::new()` (normalized `[0, 1]²`) and `VectorPathBuilder::with_viewbox(x, y, width, height)` (auto-maps viewbox coordinates into `[0, 1]²`).
  - `move_to(x, y)`, `line_to(x, y)`, `quad_to(cx, cy, x, y)`, `cubic_to(c1x, c1y, c2x, c2y, x, y)`, `arc_to(rx, ry, x_axis_rotation_deg, large_arc, sweep, x, y)`, `close()`.
  - Convenience presets on `VectorPath`:
    - `VectorPath::from_svg_d(d: &str) -> Result<VectorPathBuilder, PathError>` (normalized `[0, 1]²`)
    - `VectorPath::from_svg_d_in_viewbox(d: &str, viewbox: [f32; 4]) -> Result<VectorPathBuilder, PathError>`
    - `VectorPath::cubic_curve(p0, c1, c2, p3, stroke)` (one-liner for node-graph connectors & easing curves)
- `Shape` constructors:
  - `Shape::path(path: VectorPath) -> Self`
  - `Shape::stroked_path(builder_or_path, width)` convenience helpers.
  - Dashed curved strokes reuse existing `Style::stroke_pattern(StrokePattern)` via `PolygonData::from_shape_with_stroke`, matching `Shape::Line`.

---

## 5. CPU Lowering & Exact Math (`src/math/path.rs` & `src/math/sdf.rs`)

All pure geometry lives in `src/math/` with zero GPU dependencies so unit tests and `proptest` cover every edge case directly.

### 5.1 Cubic Bézier → Quadratic Bézier Lowering

- **Why:** Closed-form quadratic Bézier SDF (cubic polynomial root) and closed-form quadratic winding (quadratic polynomial root) have **zero iterative Newton/bisection loops** in WGSL, guaranteeing bounded execution time and eliminating WebGPU driver divergence.
- **Algorithm (standard midpoint-error subdivision):**
  1. Given cubic `(P0, P1, P2, P3)`, compute the single-quadratic midpoint approximation error vector:
     `err = (P0 - 3*P1 + 3*P2 - P3) / (4 * sqrt(3))` (exact bound on Hausdorff deviation between a cubic and its midpoint-elevated quadratic is `||P0 - 3P1 + 3P2 - P3|| / (12 * sqrt(3))`, tightened conservatively by `1 / 4√3` or exact `||d3|| / 36`).
  2. Number of uniform subdivisions `n = ceil((||P0 - 3P1 + 3P2 - P3|| / (36.0 * tol))^(1/3))` clamped to `[1, MAX_CUBIC_SUBDIVISIONS]` (`16`), where `tol = PATH_FLATTEN_TOLERANCE` (`2e-4` normalized units → `< 0.2 px` on a 1000 px quad, `< 0.05 px` on a 256 px icon).
  3. Split cubic into `n` sub-cubics via de Casteljau; convert each sub-cubic `(A, B, C, D)` to quadratic `(A, (3B + 3C - A - D) / 4, D)` (exact $C^1$ endpoint positions and tangents at sub-segment boundaries when split symmetrically, or exact midpoint quadratic `Q = 0.75*(B + C) - 0.25*(A + D)`).
  4. Drop zero-length degenerate segments (`length(P2 - P0) < 1e-7 && length(P1 - P0) < 1e-7`).

### 5.2 SVG Elliptical Arc (`A` / `a`) → Cubic → Quadratic

- Implement SVG 1.1 Implementation Notes F.6.5–F.6.6 (endpoint-to-center parameterization):
  - Handle `rx == 0 || ry == 0` as a straight `line_to`.
  - Scale up radii if `lambda > 1` so endpoints are always reachable.
  - Split sweep into `<= 90°` segments and convert each arc piece to its exact cubic Bézier (`k = 4/3 * tan(Δθ / 4)`), then pass through the cubic-to-quadratic lowerer.

### 5.3 Zero-Dependency SVG `d="..."` Parser

- Pure Rust, no panics, supports full SVG 1.1 / 2.0 path grammar:
  - Commands: `M/m`, `L/l`, `H/h`, `V/v`, `Q/q`, `T/t`, `C/c`, `S/s`, `A/a`, `Z/z`.
  - Implicit repeated commands (`M` followed by pairs becomes `L`; `m` becomes `l`).
  - Whitespace/comma optional separators, adjacent signs (`10-20`), adjacent decimals (`.5.5`), scientific notation (`1e-4`), and compact arc flags (`a5 5 0 0110 0` → `large_arc=0, sweep=1, x=10, y=0`).
  - Smooth control-point reflection (`S/s` reflects previous cubic control point; `T/t` reflects previous quadratic control point; resets when previous command wasn't matching curve type).

### 5.4 Limits Derivation (`docs/reference/LIMITS.md` + `tests/limits_register.rs`)

- **`PATH_MAX_SEGMENTS = 512`:** Per-fragment analytic evaluation loops over lowered segments with AABB early-skip. At 512 segments, each lowered path uses `1024 × 16 B = 16 KiB` of `polygon_vertices` and stays safely within the `< 2 ms` 120 Hz budget on mid-range GPUs for typical UI bounds while rejecting 10,000-segment illustrations cleanly (`PathError::TooManySegments`) rather than stalling the GPU watchdog (TDR).
- **`PATH_CURVE_TOLERANCE = 2e-4`:** Normalized coordinate error bound (`0.2 px` on a 1000 px quad, well below 8-bit 1/256 coverage precision).
- **`PATH_MAX_CUBIC_SUBDIVISIONS = 16`:** Bounds per-cubic work for extreme cusps while keeping cubic-to-quadratic error within tolerance.
- Register all constants in `docs/reference/LIMITS.md` and `tests/limits_register.rs`.

---

## 6. GPU Storage Layout & Shader Math

### 6.1 `PolygonRecord` Encoding for `SHAPE_PATH = 6`

No changes to `PolygonRecord` size (48 bytes) or bind-group layout:

| `PolygonRecord` Field | Meaning for `shape_type == 6` (`SHAPE_PATH`) |
|---|---|
| `params0` | `[stroke_width_px, miter_limit, dash_px, gap_px]` (`0.0` for filled paths) |
| `params1` | `[min_x, min_y, max_x, max_y]` (path-level normalized AABB) |
| `first_vertex` | Start index in `polygon_vertices` (assigned by `Runs` at sync time) |
| `vertex_count` | Lowered segment count `N` (`polygon_vertices` holds `2 * N` `vec4<f32>` entries) |
| `flags` | Bit 0: `is_stroke` (`0`=fill, `1`=stroke); Fill: Bit 1: `fill_rule` (`0`=NonZero, `1`=EvenOdd); Stroke: Bits 1..3: `cap` (`0`=Round, `1`=Square, `2`=Flat), Bits 3..5: `join` (`0`=Miter, `1`=Round, `2`=Bevel) |
| `scalar` | `dash_offset_px` |

### 6.2 Per-Segment Packing in `polygon_vertices`

Each segment `i ∈ [0, N)` occupies two consecutive `vec4<f32>` entries at `base = first_vertex + 2u * i`:

- **`v0 = polygon_vertices[base]`:** `[p0.x, p0.y, p1.x, p1.y]` (normalized `[0, 1]²`; for straight lines `p1 = 0.5 * (p0 + p2)`)
- **`v1 = polygon_vertices[base + 1u]`:** `[p2.x, p2.y, meta_bits, 0.0]`
  - `meta = u32(v1.z)` (small exact integer `0..15`, avoiding `bitcast` NaN hazards):
    - Bit 0 (`1u`): `SEG_IS_QUAD` (`0` = straight line `p0→p2`, `1` = quadratic Bézier `p0, p1, p2`)
    - Bit 1 (`2u`): `SEG_CONTOUR_START`
    - Bit 2 (`4u`): `SEG_CONTOUR_END`
    - Bit 3 (`8u`): `SEG_CONTOUR_CLOSED`

*(Note: for filled paths, open contours have their closing line segment appended during CPU lowering so the GPU fill loop never needs special-case implicit-close branching!)*

### 6.3 Shared Pure WGSL Math (`src/backend/shaders/common.wgsl`)

Mirrored 1:1 in `src/math/sdf.rs` for CPU testing:

1. **`sd_segment_dist_t(p, a, b) -> vec2<f32>`:** Returns `(dist_sq, t)` for line segment `a → b`.
2. **`sd_quad_bezier_dist_t(p, A, B, C) -> vec2<f32>`:**
   - Guard collinear / near-collinear quadratics (`abs(cross(B - A, C - A)) < 1e-4 * dot(C - A, C - A)`) by falling back cleanly to `sd_segment_dist_t(p, A, C)` (prevents `0/0` NaNs on flat curves).
   - Otherwise solve the depressed cubic `t³ + p*t + q = 0` analytically (Inigo Quilez's Cardano / trigonometric 3-root closed form), clamp roots to `[0, 1]`, and return `(min_dist_sq, best_t)`.
3. **`quad_bezier_winding(p, A, B, C) -> i32`:**
   - Early-out if `p.y < min(min(A.y, B.y), C.y)` or `p.y >= max(max(A.y, B.y), C.y)` (strict half-open interval on `y` prevents double-counting shared vertices across adjacent segments!).
   - Solve `y(t) - p.y = (A.y - 2*B.y + C.y)*t² + 2*(B.y - A.y)*t + (A.y - p.y) = 0`:
     - Handle linear case (`abs(a_y) < 1e-6`) with single root `-c_y / b_y`.
     - For each real root `t` where the half-open crossing rule holds (using exact endpoint-y tie-breaking identical to `sd_polygon_general_buf` so shared vertices at `p.y == A.y` or `p.y == C.y` never double-count or miss!), evaluate `x(t)` and tangent `dy/dt(t)`: if `x(t) > p.x`, add `+1` for upward crossing and `-1` for downward crossing.
4. **`quad_bezier_arc_length(A, B, C, t_end) -> f32`:**
   - 3-point Gauss-Legendre quadrature on `[0, t_end]` over `||B'(u)||` (~6 FLOPs, `< 0.1%` error on well-behaved quadratics) — evaluated **only** when `dash > 0.0 && gap > 0.0` so non-dashed paths pay zero arc-length cost, and dashed paths stay exact in physical pixels even on non-square/resized quads!
5. **`sd_path_cap(p, endpoint, out_tangent, half_width, cap_style) -> f32`** and **`sd_polyline_join(...)`** (already in `common.wgsl`!):
   - Exact endpoint tangents: start tangent `normalize(p1 - p0)` (falling back to `p2 - p0` if `p1 == p0`), end tangent `normalize(p2 - p1)` (falling back to `p2 - p0`).
   - Flat/square caps clip or extend half-planes at open contour endpoints; miter/bevel/round joins apply at consecutive segment boundaries and closed-contour wrap-around.

### 6.4 Per-Fragment Early-Out & WebGPU Uniformity

- **Whole-path AABB early-out (stroked & filled):** Expand `rec.params1` (`[min_x, min_y, max_x, max_y]`) to physical pixel bounds; for a fragment strictly outside the expanded AABB, the distance to the AABB is a safe lower bound (or exact when outside strokes).
- **Per-segment AABB early-skip:** Before running `sd_quad_bezier_dist_t`, compute `seg_min = min(min(a, b), c)`, `seg_max = max(max(a, b), c)`, and `aabb_d2 = dot(max(max(seg_min - p, p - seg_max), vec2(0.0)), ...)`. If `aabb_d2 >= best_d2`, skip the cubic root solver completely!
- **WGSL WebGPU rules:**
  - Zero `textureSample` calls inside any shape SDF function (`calculate_shape_sdf` runs purely on storage buffers and uniforms).
  - Parenthesize every comparison inside vector constructors (`vec3<bool>((a < b), ...)`).
  - Verify with `cargo test --test wgsl_web_validation -- --ignored` (headless Chrome).

---

## 7. Complete File & Module Touchpoints

### `lumina` (`<workspace>/lumina`)

| File | Change |
|---|---|
| `src/math/path.rs` *(new)* | Cubic→quadratic subdivision, SVG arc→cubic conversion, zero-dep SVG `d` parser, AABB calculation |
| `src/math/sdf.rs` | CPU mirrors of `sd_segment_dist_t`, `sd_quad_bezier_dist_t`, `quad_bezier_winding`, `quad_bezier_arc_length`, `sd_vector_path_fill`, `sd_vector_path_stroke` + `proptest` invariants |
| `src/api/path.rs` *(new)* | `VectorPath`, `VectorPathBuilder`, `FillRule`, `PathStroke`, `PathError` |
| `src/api/shape.rs` | Add `Shape::Path(Box<VectorPath>)`, constructors, `shape_type_id() => 6`, `needs_polygon_buffer() => true`, `vertex_count() => 0` |
| `src/api/mod.rs` & `src/lib.rs` | Export `VectorPath`, `VectorPathBuilder`, `FillRule`, `PathStroke`, `PathError` |
| `src/backend/polygon_buffer.rs` | Lower `Shape::Path` in `PolygonData::from_shape` and apply `StrokePattern` in `from_shape_with_stroke`; update exhaustive `needs_polygon_buffer_agrees_with_from_shape` test |
| `src/backend/shaders/common.wgsl` | Shared pure quadratic Bézier SDF, winding, Gauss-Legendre arc length, cap helpers |
| `src/backend/shaders/sdf.wgsl` | Add `SHAPE_PATH = 6u`, `sd_vector_path_buf`, dispatch in `calculate_shape_sdf`, clip by `sd_box_2d(p, half_size)` |
| `src/backend/shaders/material.wgsl` | Add `sd_vector_path_buf` and `shape_type == 6u` branch in `sdf_for_shape` (enables curved Liquid Glass / backdrop blur) |
| `src/compositor/backdrop.rs` | Add `ClipShape::Path { id: u32 }`, handle `6` in `from_quad` and `lower` |
| `src/api/style/style/query.rs` | Hash `Shape::Path` in `hash_shape` |
| `src/compositor/clipped/damage_plan.rs` | Hash `Shape::Path` in `hash_alpha_mask` |
| `src/tools/inspector.rs` | Label `Shape::Path(_)` as `"Path"` |
| `docs/reference/LIMITS.md` & `tests/limits_register.rs` | Document & register `PATH_MAX_SEGMENTS`, `PATH_CURVE_TOLERANCE`, `PATH_MAX_CUBIC_SUBDIVISIONS` |
| `examples/shapes/vector_paths_demo.rs` *(new)* | `AppLoop` demo: holed `EvenOdd`/`NonZero` SVG shapes, dashed Bézier connectors, `clip-path: path(...)`, curved Liquid Glass card, animated morphing silhouette |
| `tests/visual/vector_paths.rs` *(new)* | Headless GPU visual tests covering all paths & composition seams |
| `docs/analyses/PATH_GENERALITY.md` & `CHANGELOG.md` & `README.md` | Mark Near Tier shipped, add `## [Unreleased] ### Added` bullet, update shape table |

### `lumina-ui` & `lumina-website` (Docs & Re-export Parity)

- `lumina-ui/src/lib.rs`: re-export `VectorPath`, `VectorPathBuilder`, `FillRule`, `PathStroke`, `PathError` alongside `Shape`.
- `lumina-website`: update `engine.html` / `docs/index.html` shape list + run `./build.sh docs`.

---

## 8. Implementation Sequence (Tomorrow)

Create sibling worktree first:
```bash
git -C <workspace>/lumina worktree add ../lumina-vector-paths -b feat/gpu-vector-paths
```

1. **Phase 1 — Pure Math & Parser (`src/math/path.rs`, `src/math/sdf.rs`):**
   - Implement cubic→quadratic lowering, SVG elliptical arc conversion, SVG `d="..."` parser, and CPU SDF/winding/stroke mirrors.
   - Lock down with exhaustive unit tests + `proptest` (zero NaN/Inf, flat/collinear cubics, cusps, self-intersecting star `NonZero` vs `EvenOdd`, concentric ring hole, shared-vertex horizontal ray tie-breaking, viewbox normalization, malformed SVG errors).
2. **Phase 2 — Public API & Engine Plumbing (`src/api/path.rs`, `shape.rs`, `polygon_buffer.rs`, `backdrop.rs`, `query.rs`, `damage_plan.rs`, `inspector.rs`):**
   - Wire `Shape::Path` through all 6 exhaustive match arms, register limits in `LIMITS.md` + `limits_register.rs`, verify `view_and_style_stay_compact` and `needs_polygon_buffer_agrees_with_from_shape`.
3. **Phase 3 — Shaders (`common.wgsl`, `sdf.wgsl`, `material.wgsl`):**
   - Implement shared quadratic Bézier SDF/winding/arc-length in `common.wgsl`, dispatch `SHAPE_PATH = 6u` in `sdf.wgsl` and `material.wgsl`.
   - Validate immediately with `cargo test --test wgsl_web_validation -- --ignored`.
4. **Phase 4 — Visual Tests, Demo & Composition Hardening:**
   - Write `tests/visual/vector_paths.rs` (no stored reference images; pixel + same-run `compare_renders` assertions):
     1. Holed concentric shape (`EvenOdd` vs `NonZero` opposite/same winding — interior hole stays background color).
     2. `stroking_with_the_fill_colour_leaves_the_silhouette_unchanged` extended to curved `Shape::Path` (verifies conserved 3×3 AA partition on curves!).
     3. Open & closed curved strokes: `Round` / `Flat` / `Square` caps, `Miter` / `Round` / `Bevel` joins, and animated dashed Bézier (`StrokePattern` offset shifts dash phase smoothly).
     4. CSS `clip-path: path(...)` via `View::clip_shape(Shape::path(...))` clipping child quads & text cleanly.
     5. Curved `BackdropRegion` / Liquid Glass card (`material.wgsl` parity).
     6. SVG `d="..."` round-trip (comparing a known circle/rounded-rect SVG path against analytic `Shape::Ellipse` / `Shape::RoundedRect` via `compare_renders`).
   - Add `examples/shapes/vector_paths_demo.rs`, render headlessly via `--snap /tmp/vector_paths_demo.png --scale 2` and inspect.
   - Run `scripts/review_renders.sh` and inspect every diffed scene.
5. **Phase 5 — Verification & Docs Parity:**
   - `cargo test --features testing`
   - `cargo test --features testing,hdr,text-sdf,svg,color-fonts -- --ignored`
   - `cargo test --test wgsl_web_validation -- --ignored`
   - `cargo test --test limits_register`
   - `cargo check --no-default-features` + `cargo check --target wasm32-unknown-unknown --no-default-features --features text,webgpu`
   - `cargo lint` + `cargo doc --no-deps --lib` + `cargo semver-checks`
   - Update `CHANGELOG.md`, `README.md`, `PATH_GENERALITY.md`, `lumina-ui` re-exports, and `../lumina-website` (`./build.sh docs`).
