# Pixel-Period Gradient Tiling

**Status:** Complete (implemented 2026-07-14, branch `px-period-gradient`)

**As-built notes:** Implementation matches the plan. `SdfFrameUniforms._pad_debug`
donated one slot to `scale: f32` (set via `with_scale` at all ten construction
sites — nine in `compositor.rs`, one in the `frame_uniforms` choke point).
`gradient_utils.wgsl` threads `scale` as a `gradient_evaluate` parameter to stay
uniform-free; `sdf.wgsl` reads `frame.scale` directly. Fixtures are numeric row
scans plus one golden (`gradients/px_period_pinstripes`); the period=0 sweep
left every existing gradient golden bit-identical. §5 consumers and §7
follow-ups remain open.
**Motivating feature:** Aqua pinstripe surfaces in lumina-ui — striped menu
backgrounds whose 4px bands must not stretch with the menu's content-driven
height. Chosen over px-tiled texture materials (the 2D-bitmap alternative)
because every near-term consumer is a 1D periodic pattern and gradients are
procedural, serializable, resolution-independent, and animatable; the texture
route remains a separate future plan if a genuinely 2D consumer (brushed
metal, dot grids) materializes.

## 1. Motivation

Gradient stop positions are normalized to the box. A repeating gradient's
period is therefore a *fraction of the quad*, so fixed-pixel patterns are only
expressible when the quad's size is known and constant at build time. Today's
consumers work around this by pinning the box size:

- lumina-ui's Aqua demo wallpaper renders on a fixed 2400px-tall view instead
  of `fill()`, so its `8px / 2400` stop fractions stay 4px bands.
- lumina-ui's `aqua_widgets` golden scene forces its striped box to fill the
  canvas for the same reason.
- Striped **menus** — the signature Aqua surface — are not possible at all: a
  menu's height depends on its items, and a theme is static data.

The primitive this plan adds: a gradient may declare its pattern period in
**logical pixels along the gradient axis**. Stop positions keep their `0..=1`
meaning *within one period*; the tile mode decides what happens past it. A
period of `0` (the default) preserves today's box-normalized behavior exactly.

Secondary wins that fall out of the same field:

- A **phase offset** (also px) makes the pattern slide without rebuilding stop
  lists — the classic candy-stripe indeterminate progress bar is
  `phase_px = f(time)`.
- The pattern is pure data, so it survives theme serialization
  (`THEME_SERIALIZATION_PLAN.md`'s gap is capability that lives only on
  `Material`; this adds capability on the serializable side).

## 2. As-built survey (verified 2026-07-14)

| Piece | State | Where |
|---|---|---|
| `GradientDefinition` GPU struct | 256 bytes, `config: [type, tile_mode, color_space, stop_count]`; linear uses only `params0[0]` (angle) — `params0[1..3]`, all of `params1`, and `_padding` are free for linear | `src/backend/gradients.rs:150-190` |
| Builder | `Gradient::linear(angle).stop(c, p).repeating().build()`; `tile_mode` ∈ Clamp/Repeat/Mirror | `gradients.rs:274-590` |
| Shader sampling | `gradient_evaluate(grad, local_pos, size)` receives quad-local position and size **in physical px**; computes `local_uv = local_pos / size`, then `gradient_compute_linear_t(uv, angle)` = `dot(uv + 0.5, dir)`; `gradient_sample` applies tile mode then walks stops | `gradient_utils.wgsl:123-129, 198-316` |
| Shader duplication | The whole gradient block is duplicated in the SDF shader and must be kept in sync by hand | `sdf.wgsl:1416-1533` |
| Frame uniforms | `SdfFrameUniforms` is 48 bytes with two spare pad slots (`_pad_debug_b/_c` in WGSL); carries `blend_space` the same way this plan needs `scale` | `pipelines/sdf.rs:35-57`, `sdf.wgsl:205-215` |
| DPR handling | Quads are scaled to physical px before upload (`q.scaled(scale)` in the compositor); shaders never see the scale factor today | `compositor.rs` scaled-quad buffer |
| Visual fixtures | `tests/visual/gradients.rs` exists; scale-parameterized render fixtures exist (the text/backdrop/clip scale sweep) | `tests/visual/` |

## 3. Design

### Semantics

A linear gradient gains two optional lengths, both in **logical px measured
along the gradient axis**:

- `period_px` — the pattern (all stops, positions `0..=1`) spans this many
  logical pixels instead of the box's projection. `0.0` = box-normalized
  (today's behavior, the default).
- `phase_px` — shifts the pattern along the axis. Applied only when
  `period_px > 0`.

The tile mode stays orthogonal and applies *after* period normalization:

| tile mode | with `period_px = 8` |
|---|---|
| `Repeat` | 8px pattern tiles forever — pinstripes |
| `Mirror` | 8px pattern ping-pongs — symmetric bands |
| `Clamp` | pattern renders once in its first 8px, then holds the edge color |

Logical px: the shader multiplies by the frame's scale factor, so a 4px band
is 8 physical px on a 2x display — consistent with every other `Style` unit.

### Data layout (no GPU layout change)

`params0` for **linear** becomes `[angle, period_px, phase_px, 0]` — the three
slots are `0.0` today, so existing gradients are bit-identical and the change
is invisible to `Clamp`-mode and box-normalized gradients.

Radial and conic are **out of scope for v1** (see §7); if radial ever wants a
px ripple period, its slot is `params1[2]` (radial `params0` is full).

### Builder API (`src/backend/gradients.rs`)

```rust
/// Pattern period in logical px along the gradient axis. The stops'
/// 0..=1 positions span one period; the tile mode decides what happens
/// beyond it. `0.0` (default) spans the box, today's behavior.
/// Linear gradients only; ignored (debug_assert) for radial/conic in v1.
pub fn period_px(mut self, period: f32) -> Self;

/// Shifts the pattern along its axis, in logical px. Only meaningful
/// with a nonzero period; animate this for marquee/barber-pole motion.
pub fn phase_px(mut self, phase: f32) -> Self;
```

Composes with the existing `.repeating()` / `.mirror()`:
`Gradient::linear(90.0).stop(gray, 0.0).stop(gray, 0.5).stop(white, 0.5).stop(white, 1.0).repeating().period_px(8.0)`
is the Aqua pinstripe, on any box, forever.

### Shader math

In both copies of the gradient block (`gradient_utils.wgsl`, `sdf.wgsl`):

```wgsl
// gradient_evaluate, linear arm:
let period = grad.params0.y;
if period > 0.0 {
    // Distance in physical px along the axis from the box corner,
    // normalized by the physical period. Tile mode applies downstream.
    let dir = vec2<f32>(cos(angle), sin(angle));
    let corner_pos = local_pos + size * 0.5;       // physical px from corner
    let t_px = dot(corner_pos, dir);
    t = (t_px - grad.params0.z * frame.scale) / (period * frame.scale);
} else {
    t = gradient_compute_linear_t(local_uv, angle); // unchanged
}
```

`frame.scale` is new: `SdfFrameUniforms._pad_debug` donates one slot
(`scale: f32`, default `1.0`), mirrored in the WGSL struct — same pattern as
the `blend_space` flag. Every place that constructs frame uniforms sets it
from the compositor's scale: the main pass, and the RTT passes that build
their own uniforms (layer-filter dispatch arm, scroll-container RTTs,
overlay/screen phases — grep `SdfFrameUniforms::without_cursor` /
`::new` call sites; they all have `scale` in scope).

Note `gradient_evaluate` has no access to frame uniforms in
`gradient_utils.wgsl` today — thread `scale: f32` as a parameter through
`gradient_evaluate` (and the material-side caller) rather than reaching for a
global, keeping the utils file uniform-free. In `sdf.wgsl` the frame uniform
is in scope directly.

### Aliasing floor

Hard stops at a 1px band shimmer. v1 documents a floor rather than solving
AA: periods below ~2px per visible band render but are not supported
output (rustdoc on `period_px`). Analytic edge AA (soften each stop boundary
by half a fragment width, cheap since `fwidth(t_px)` is available) is noted
as follow-up work, not gold-plated now.

## 4. Implementation steps

1. **`gradients.rs`** — `period_px`/`phase_px` builder fields + packing into
   `params0[1..2]` at `build()`; `debug_assert!` linear-only; unit tests for
   packing and defaults.
2. **`sdf.rs` / WGSL uniform structs** — `_pad_debug` slot → `scale: f32`
   (Rust + both WGSL mirrors); default `1.0`; set from compositor scale at
   every uniform construction site.
3. **`gradient_utils.wgsl` + `sdf.wgsl`** — the linear-arm period math above,
   in both copies. (Resist the urge to de-duplicate the shader block in this
   plan; that's its own cleanup.)
4. **Visual fixtures** (`tests/visual/gradients.rs`):
   - `stripes_are_px_stable`: the same 8px-period gradient on a 64px-tall and
     a 256px-tall quad; assert per-pixel (numeric scan, not eyeball — thin
     stripes moiré in image viewers) that both render 4px bands.
   - `stripes_scale_with_dpr`: scale=2 render shows 8-physical-px bands.
   - `phase_shifts_the_pattern`: `phase_px: 4.0` inverts which band is where.
   - Clamp + period: pattern once, then edge hold.
   - Existing gradient goldens unchanged (period=0 regression sweep).
5. **Docs** — rustdoc on the two builders; a line in the style/gradient guide
   if one exists.

Estimated scope: ~40 lines Rust, ~30 lines WGSL ×2, fixtures. No public API
breaks; no golden re-baselines (default path bit-identical).

## 5. Consumers (lumina-ui follow-ups, not part of this plan)

- **De-hack the pinstripes**: the demo wallpaper drops its fixed 2400px box
  for `fill()` + `period_px(8.0)`; the `aqua_widgets` golden scene drops its
  canvas-filling workaround. Both noted in
  `lumina-ui/docs/completed/AQUA_THEME_PLAN.md` as-built.
- **Striped Aqua menus** (the motivating feature): `MenuTheme` grows
  `background_gradient: Option<GradientDefinition>` rendered as the menu's
  `inline_gradient` — composing with the menu's existing theme border and
  shadow, *no* `MenuTheme.material` takeover needed. Panels/window chrome can
  follow the same pattern.
- **Candy-stripe indeterminate progress**: a diagonal two-stop repeat with
  `phase_px` driven per-frame — future progress-widget work.

## 6. Testing & verification

Covered in step 4; the two invariants that matter:

1. **Px-stability across box sizes** — the entire point; asserted numerically
   on two heights.
2. **Zero change for period=0** — every existing gradient golden passes
   untouched, proving the default path is bit-identical.

## 7. Out of scope

- Radial/conic px periods (slot reserved: radial `params1[2]`); no consumer.
- Analytic stop-edge AA (documented floor instead; follow-up).
- ~~De-duplicating the gradient WGSL block across `gradient_utils.wgsl` and
  `sdf.wgsl` — worth doing, separately.~~ **Resolved 2026-07-23 by deletion.**
  There was never a second live copy: no Rust ever included
  `gradient_utils.wgsl`, so `sdf.wgsl` was the only compiled gradient block and
  the "duplicate" was an unbuilt reference copy that had already drifted (it
  never received `aa3afa8`'s repeating/mirrored stop-range scaling). Nothing to
  de-duplicate into — an include system for a block with one consumer would be
  the abstraction, not the fix. If a second shader ever needs gradients, that is
  when composition earns its keep.
- Px-tiled **texture** materials (the 2D-bitmap sibling: brushed metal, dot
  grids, checkerboards) — its own plan when a 2D consumer exists.
- The lumina-ui consumers in §5.
