# Scroll Timeline — Implementation Plan

**Status:** COMPLETE on `scroll-timeline` (2026-09-10) — engine, runner, tests, and example
landed; see §12 for how the build differs from the design below.
**Date:** 2026-09-10.
**Consumer:** the lumina-ui iPhone-Duo capability demo (sections whose copy fades and rises
as they enter the viewport, a hero that scales and blurs as the page scrolls past it, a dot
navigation that fills with page progress), and generally any scroll-linked visual: parallax
layers, collapsing headers, reveal-on-scroll.

> CSS model being matched: `animation-timeline: scroll(<scroller> <axis>)` maps a scroll
> container's offset to progress; `animation-timeline: view(<axis> <inset>)` maps an
> element's own position through its scroller's viewport to progress, with
> `animation-range` selecting `entry`, `exit`, `cover`, or `contain`. The progress drives
> `@keyframes`. Core Animation has no declarative equivalent; UIKit apps compute it in
> `scrollViewDidScroll`. Flutter apps read a `ScrollController` inside `build`.

---

## 1. Summary

Scroll offsets already reach paint without a rebuild: the runner drives them into
`ViewTree::scroll_offsets` each frame and the scene, text, and hit-test walks translate
children by them. There is also a per-node effective style resolved at paint time
(`compute_effective_style`) and a generic 0..1 channel (`InteractionContext::set_value`)
that lerps a `StyleOverride` into it. What does not exist is any mapping from scroll
position to a style value. Apps can compute one by reading the scroll `Signal` inside a
build closure, but that reintroduces a full rebuild at 240 Hz during a fling and styles the
frame with the previous frame's offset (the rebuild at frame step 4 precedes this frame's
physics at step 7).

This plan adds a `ScrollTimeline` on `View`: a declarative description of which scroll
container, which axis, and which range yields progress `t ∈ [0, 1]`, plus scroll keyframes
(`Vec<(f32, StyleOverride)>`) that `t` interpolates. The engine evaluates every timeline
once per frame after layout, when both the offset and the laid-out bounds are current, and
writes `t` into `InteractionContext`. `compute_effective_style` applies the keyframes at the
lowest precedence, below the value channel and the interaction states. No build closure
runs, no taffy pass runs, and the style is exact for the offset being painted.

---

## 2. Verified inventory (2026-09-10)

All line numbers checked today against `main` in both repositories.

**Offsets are a paint-phase translate.** `ViewTree::scroll_offsets: HashMap<ViewId,
InterpolatedOffset>` (`src/layout/view_tree.rs:273`; `InterpolatedOffset { prev, current,
baked }` at `:75`). Written by `set_scroll_offset_current_by_key` (`:2071`); advanced by
`tick_scroll_offsets` (`:2184`); read by the scene walk with interpolation
(`view_tree_scene.rs:1290`), the quad walks (`view_tree_render.rs:648, 852`), text
(`view_tree_text.rs:391, 773`), and hit testing (`view_tree_hit_test.rs:147, 245, 320`).
`taffy_layout.rs` has no reference to scroll offsets. Offsets survive `set_root` by
re-keying (`view_tree.rs:744-805`). The stored value is the children's translate, i.e. the
*negative* of the scroll position; lumina-ui writes `-offset` (`scroll_registry.rs`,
`apply_offsets`).

**Containers.** The viewport is the view with `Overflow::Scroll` (`view_tree.rs:2575`);
`scroll_ancestors_of_key(key) -> Vec<(String, Rect)>` (`:2561`) lists them nearest-first
with layout-space rects; `view_by_key` (`:2533`) resolves a key to `(ViewId, Rect)`;
`content_size(id)` / `content_size_by_key` (`:1306, :1319`) return taffy's scrollable
overflow. In lumina-ui the offset entry lives on the viewport's *content child*
(`ScrollContainer::content_key`, `scroll_registry.rs`), not on the viewport itself.

**Frame order** (`lumina-ui/docs/reference/APP_RUNNER.md`, "Anatomy of a frame"; code in
`lumina-ui/src/app.rs`): rebuild at step 4 (`app.rs:1741`); `tick_scroll_offsets` at step 6
(`:1787`); 240 Hz ticks with `scroll_registry::drive_physics` at step 7 (`:1800`);
`drive_offsets(tree)` at step 10 (`:1833`); `layout_view_tree` at step 14 (`:1895`);
`update_presence_animations` at step 15 (`:1908`); `drive_bounds(tree)` then
`after_layout` at step 17 (`:1959`); render at step 19 (`:2034`) with the engine's
interpolation `alpha`. Bounds are first current at step 17.

**The build is dirty-driven and scroll never dirties it.** `if self.needs_rebuild.get()`
(`app.rs:1741`). `ScrollController::tick` (`scroll_controller.rs:506`) sets the
`Signal<ScrollState>` on every moving tick, but `scroll_view` reads it only through
quantised `Computed`s (`scroll_view.rs:415-429`, `:450-463`, `:947-957`). A signal read in
the root build closure re-runs the whole build (`create_build_effect`, `app.rs:1130`).
`component()` scopes a rebuild to a subtree (`lumina-ui/src/component.rs:136`) but still
re-runs a closure and re-patches.

**Paint-time style.** `ViewTree::compute_effective_style(view, state) -> Style`
(`view_tree.rs:3526`): built `Style`, then `interactive.value` lerped by
`anim_state.value.position()` (`:3538`), then selected → hover → focused → pressed →
disabled, then drag-over. Read at `view_tree_render.rs:765` before translation
(`:779-782`), perspective (`:787`), opacity folding (`:790-796`), and quad emission
(`:823-828`). `ViewAnimationState` (`src/layout/animation.rs:48`) is six `Spring1D`
channels; `value` is excluded from `set_targets` (`:125`) and driven by
`InteractionContext::set_value` (`interaction_state.rs:393`), which raises `state_changed`
only on a real change. `InteractionContext` is keyed by stable string key and survives
rebuilds (`interaction_state.rs:68`); `prune_animations` (`:600`) drops dead keys.
`Style::apply_override(&StyleOverride, t)` (`style.rs:2653`). Animatable fields
(`style_override.rs:39-123`): background, border width/colour, box shadows, filter chain,
inline gradient, corner radii, `scale_3d`, `rotation`, `rotation_3d` (slerp), `skew_x`,
`translation`, `subtree_scale`, text colour, brightness, saturation, opacity,
`backdrop_blur`, `width_percent` (the one layout property; forces relayout via
`apply_value_overrides_to_layout`, `view_tree.rs:1368`), outline width/colour/offset.

**Caches.** `should_bypass_content_caches(state)` (`view_tree.rs:3457-3463`) is
`is_animating || state_changed || has_active_ripples_or_reveals ||
has_continuous_animations || has_active_presence`; its doc says scroll motion is
deliberately absent because content-layer validity is per container.
`set_node_transform_by_key` (`:2101`) calls `scene_cache.invalidate_key(key)` on write.

**Keys.** Auto-keys are assigned only to views where `is_interactive()` is true
(`api/view.rs:1330`: interactive styles, handlers, user data, drag, pan, or
`hit_testable`). A view carrying only a timeline has no key today.

**Existing progress mappings.** The scrollbar thumb, `scroll_registry.rs:186-200`:
`(offset / max_scroll).clamp(0, 1) * travel`, written as a child translate. This is a
one-off scroll timeline for one output. `ScreenTransition::set_progress` (`:420`) and
`ViewTransition::interpolate` (`view_transition.rs:213`) are the gesture-drives-progress
precedent at whole-tree granularity. `KeyframeAnimation<T>` (`math/keyframe.rs:228`) is
time-driven (`update(dt)`, no `value_at(progress)`) and consumed by nothing in `layout/`
or lumina-ui. `TimingFunction::evaluate(t)` exists (`math/timing.rs:130`) and is `Copy`.

**Nothing in either repo mentions scroll-driven animation.** No sticky, no parallax against
a scroll offset, no toolbar collapse. `SCROLL_PHYSICS_PRIMITIVE_PLAN.md:389-403` names
engine-managed scrolling as the north star; this plan is compatible with it and gives it a
second consumer.

---

## 3. Why a primitive rather than the signal

Three reasons, in order of weight.

1. **Correctness.** The rebuild runs before this frame's physics; a build-time read styles
   the frame with last frame's offset while paint uses this frame's. During a fling that is a
   visible one-frame skew between the content and the effect tied to it. An engine timeline
   evaluated after `drive_offsets` and layout is exact.
2. **Cost.** A build-time read makes every moving tick a full rebuild plus relayout, which
   is what the quantised `Computed`s in `scroll_view` exist to prevent. Paint-time
   evaluation costs one `apply_override` per driven view per frame.
3. **`view()` needs layout.** An element's position within its scroller's viewport is only
   known after layout. A build closure cannot know it without a previous-frame round trip
   through a signal, which is both stale and a rebuild.

What the signal remains right for: logic that must react to scroll position by *changing
what is built* (loading the next page, swapping a section's content). That is state, not
style, and stays on the signal.

---

## 4. Design decisions

**D1 — Engine-evaluated, not runner-evaluated.** The `ViewTree` owns offsets, bounds, and
content sizes; lumina-ui's registry owns only physics. Evaluating in the engine means the
same code serves engine-managed scrolling later and headless tests today.

**D2 — Progress lives in `InteractionContext`, keyed by string.** A new
`scroll_progress: HashMap<Cow<'static, str>, f32>` beside `values`. String keys make
rebuild survival free and let `prune_animations` GC it. It is not a spring: a scroll
timeline tracks the scroll exactly, as CSS does; smoothing is out of scope (§9).

**D3 — Keyframes, with single-override sugar.** Most uses are two stops (`opacity 0 → 1`),
but "fade in, hold, fade out" as a section crosses the viewport needs three. Scroll
keyframes are `Vec<(f32, StyleOverride)>` sorted by stop. Evaluation between stops `i` and
`i + 1` at local `u`: `base.apply_override(k_i, 1.0).apply_override(k_{i+1}, u)`. Fields
absent from `k_{i+1}` hold their `k_i` value (CSS instead interpolates from the nearest
keyframe that specifies them; the difference is documented and rarely matters). Before the
first stop the first keyframe applies fully; after the last, the last does. `scroll_style(o)`
is sugar for `[(0.0, StyleOverride::new()), (1.0, o)]`.

**D4 — Lowest precedence.** Scroll-driven style is applied before the value channel and
the interaction states, so a hover highlight still wins on a parallax card.

**D5 — Source resolution walks the tree, not the registry.** `Nearest` is the closest
ancestor with `Overflow::Scroll`; `Root` is the farthest; `Key(k)` is explicit. The offset
is read from the nearest ancestor *at or below the viewport* that has a `scroll_offsets`
entry, which is the viewport itself under engine-managed scrolling and the content child
under lumina-ui's registry. The range is `content_size(viewport) − viewport size` on the
axis.

**D6 — Layout-space geometry.** `view()` progress compares the element's layout rect to the
viewport's layout rect, shifted by the container's current translate on the axis. Both are
pre-`subtree_scale`, so a scaled scroll area still measures consistently.

**D7 — `current`, not `interpolate(alpha)`.** Evaluation happens before `alpha` is known.
The mismatch is at most one 240 Hz tick of travel (about 4 ms), below the threshold at
which any consumer could see the effect lag its content. Documented, revisit only with
evidence.

**D8 — Cache discipline.** When any timeline's `t` changes, the driver calls
`scene_cache.invalidate_key(key)` for that view (the `set_node_transform_by_key` pattern)
and raises `state_changed`, so `should_bypass_content_caches` re-renders cached scroll
content that frame. Scroll-driven views change only while their container scrolls, when
that container's content layer is already being re-blitted; the added cost is re-rendering
the container's content rather than blitting it. Per-container dirtiness is a follow-up.

> **D9 withdrawn during implementation (noted here 2026-09-17).** It was never built: every view is
> auto-keyed, so a timeline never needed to count as interactive — see "D9 was unnecessary" under
> the as-built notes. Since pointer bubbling, `is_interactive()` decides hover, so a timeline must
> *not* count; `a_plain_unkeyed_view_carries_a_timeline` pins that.

**D9 — A timeline makes a view keyed.** `is_interactive()` gains `|| self.scroll_timeline.is_some()`
so auto-keys reach it. Hit-test bubbling treats it like `hit_testable`, which is harmless:
it has no handlers.

---

## 5. Public API

```rust
// src/api/scroll_timeline.rs
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScrollAxis { #[default] Vertical, Horizontal }

#[derive(Debug, Clone, PartialEq, Default)]
pub enum ScrollSource {
    /// The nearest ancestor with `Overflow::Scroll`.
    #[default] Nearest,
    /// The farthest scroll ancestor (the page).
    Root,
    /// A scroll container by key.
    Key(Cow<'static, str>),
}

/// Which part of an element's passage through the viewport spans 0..1.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewRange {
    /// 0 when the element's leading edge meets the viewport's trailing edge,
    /// 1 when its trailing edge leaves the viewport's leading edge.
    #[default] Cover,
    /// 0 when the element first fits entirely inside the viewport, 1 when it last does.
    /// For an element longer than the viewport the range is instead the span during
    /// which it covers the viewport entirely.
    Contain,
    /// 0 as the leading edge appears, 1 when the element is fully inside.
    Entry,
    /// 0 as the trailing edge starts to leave, 1 when the element is fully outside.
    Exit,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TimelineKind {
    /// Progress of the container itself: 0 at the start of its range, 1 at the end.
    Scroll,
    /// Progress of this element through the container's viewport.
    View { range: ViewRange, inset: [f32; 2] },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ScrollTimeline {
    pub source: ScrollSource,
    pub axis: ScrollAxis,
    pub kind: TimelineKind,
    /// Sub-range of the chosen range, as fractions. `[0.2, 0.6]` remaps that
    /// window to 0..1 and clamps outside it.
    pub range: [f32; 2],
    pub timing: TimingFunction,
}

impl ScrollTimeline {
    pub fn scroll() -> Self;                    // Nearest, Vertical, Scroll, [0,1], Linear
    pub fn view(range: ViewRange) -> Self;      // Nearest, Vertical, View{range, [0,0]}
    pub fn source(self, s: ScrollSource) -> Self;
    pub fn axis(self, a: ScrollAxis) -> Self;
    pub fn inset(self, leading: f32, trailing: f32) -> Self;  // logical px, View only
    pub fn range(self, start: f32, end: f32) -> Self;
    pub fn timing(self, t: TimingFunction) -> Self;
}
```

```rust
// View builders (api/view.rs)
pub fn scroll_timeline(self, timeline: ScrollTimeline) -> Self;
pub fn scroll_keyframes(self, frames: impl IntoIterator<Item = (f32, StyleOverride)>) -> Self;
pub fn scroll_style(self, at_end: StyleOverride) -> Self;   // D3 sugar

// Read-back (view_tree.rs), for dot-navs and debugging
pub fn scroll_progress(&self, state: &InteractionContext, key: &str) -> Option<f32>;
```

Usage, the Duo caption:

```rust
View::new()
    .text("Two screens. One motion.")
    .scroll_timeline(ScrollTimeline::view(ViewRange::Entry).range(0.0, 0.6))
    .scroll_keyframes([
        (0.0, StyleOverride::new().opacity(0.0).translation([0.0, 32.0])),
        (1.0, StyleOverride::new()),
    ])
```

The hero that recedes as the page scrolls:

```rust
View::new()
    .raster_image(hero)
    .scroll_timeline(ScrollTimeline::scroll().source(ScrollSource::Root).range(0.0, 0.25))
    .scroll_style(StyleOverride::new()
        .subtree_scale(0.85)
        .filter(Filter::progressive_blur(12.0, BlurRamp::vertical())))
```

---

## 6. The math

All lengths in layout space on the timeline's axis. `translate` is the container's stored
child translate (negative scroll position), so `scroll = −translate`.

**Scroll kind.**

```
max      = max(content − viewport, 0)
t_raw    = scroll / max                 (0 when max == 0)
```

**View kind.** Let `E0, E1` be the element's leading and trailing edges in content space
(layout rect minus the viewport's layout origin), `V = viewport length`, and
`inset = [lead, trail]` shrinking the viewport. Visible position `p0 = E0 − scroll`,
`p1 = E1 − scroll`. Define the scroll position at which a given edge alignment occurs:

```
enter_start = E0 − (V − trail)      // leading edge meets viewport's trailing edge
enter_end   = E1 − (V − trail)      // trailing edge meets viewport's trailing edge
exit_start  = E0 − lead             // leading edge meets viewport's leading edge
exit_end    = E1 − lead             // trailing edge meets viewport's leading edge

Cover:   [enter_start, exit_end]
Entry:   [enter_start, enter_end]
Exit:    [exit_start,  exit_end]
Contain: [min(enter_end, exit_start), max(enter_end, exit_start)]
         (shorter than the viewport: fully visible; longer: fully covering)

t_raw = (scroll − range.0) / (range.1 − range.0)
```

**Sub-range and timing.**

```
t = clamp((t_raw − range[0]) / (range[1] − range[0]), 0, 1)
t = timing.evaluate(t)
```

**Keyframes.** With stops `s_0 < … < s_n` and overrides `k_0 … k_n`:

```
t ≤ s_0 → base.apply_override(k_0, 1)
t ≥ s_n → base.apply_override(k_n, 1)
else    → i = last stop with s_i ≤ t, u = (t − s_i) / (s_{i+1} − s_i)
          base.apply_override(k_i, 1).apply_override(k_{i+1}, u)
```

`width_percent` in a scroll keyframe is rejected at the builder with a `tracing::warn!`
and ignored: a layout property driven by scroll would relayout every frame, and the
timeline is evaluated after layout by design.

---

## 7. Implementation phases

### Phase 1 — Types and pure evaluation (no GPU)

- `src/api/scroll_timeline.rs` with the types in §5 and
  `pub fn progress(timeline, geometry: TimelineGeometry) -> f32` where
  `TimelineGeometry { scroll, viewport, content, element: Option<[f32; 2]> }` holds the
  axis-projected inputs. Pure, unit-tested for every `ViewRange`, both axes, the empty
  `Contain` case, sub-ranges, and `timing`.
- `View::scroll_timeline`, `scroll_keyframes`, `scroll_style`; fields
  `scroll_timeline: Option<ScrollTimeline>`, `scroll_keyframes: Vec<(f32, StyleOverride)>`
  (sorted and validated at the builder). ~~`is_interactive()` extended (D9).~~ Withdrawn: see D9.
- Re-exports in `src/api/mod.rs` and `src/lib.rs`.

### Phase 2 — Evaluation in the tree

- `InteractionContext::scroll_progress` map with `set_scroll_progress(key, t) -> bool`
  (true on change, same epsilon discipline as `set_value`) and `scroll_progress(key)`.
  `prune_animations` retains live keys.
- `ViewTree::drive_scroll_timelines(&mut self, state: &mut InteractionContext)`: for each
  view with a timeline, resolve the source (D5), read translate, viewport rect, content
  size, and the element rect, build `TimelineGeometry`, compute `t`, and on change
  `set_scroll_progress` + `scene_cache.invalidate_key`. The set of timeline-bearing keys is
  collected once per `set_root` into a `Vec<(ViewId, key)>` so the per-frame walk touches
  only those views.
- `compute_effective_style`: apply scroll keyframes first (D4) using
  `state.scroll_progress(key)`.
- `Renderer::drive_scroll_timelines(&mut self, tree: &mut ViewTree)` facade, mirroring
  `update_presence_animations`.

### Phase 3 — Runner and docs (lumina-ui)

- `app.rs` step 17: after `scroll_registry::drive_bounds(tree)` and before `after_layout`,
  call `renderer.drive_scroll_timelines(tree)`. Overlay trees that use `snap_offsets` get
  the same call after their snap.
- `APP_RUNNER.md`: new sub-step in "Post-layout bookkeeping" with the ordering reason
  (offset and bounds both current, before render), plus a row in the callbacks table. Same
  commit as the code change.
- `UX_PATTERNS.md`: a "Scroll-linked visuals" section stating the rule: state on the
  signal, style on the timeline.

### Phase 4 — Tests

- Engine unit tests for §6 (Phase 1).
- `tests/visual/scroll_timeline.rs` (headless `ViewTree`): a column of keyed boxes inside
  an `Overflow::Scroll` view; set the content child's translate by key, `drive`, render, and
  compare against the same tree built with the interpolated static style at `t ∈ {0, 0.5,
  1}`. Goldens `scroll_timeline/view_entry_midway`, `scroll_timeline/scroll_root_quarter`.
- A cache test: two frames at the same offset hit the fragment cache; a moved offset misses
  only the driven key.
- A rebuild test: `set_root` with the same keys keeps `scroll_progress`.

### Phase 5 — Example

`lumina-ui/examples/scroll_story.rs`: hero image receding with a progressive blur ramp,
three sections whose captions enter with `ViewRange::Entry`, a card row with horizontal
parallax (`ScrollAxis::Horizontal`, `translation` keyframes), and a dot-nav whose fill reads
`scroll_progress`. Verified through the MCP server: `scroll`, `list_elements`, one
screenshot per milestone.

---

## 8. Acceptance criteria

1. During a fling no driven view is styled from a stale offset: a golden rendered mid-fling
   with `alpha = 0` equals the static equivalent for the painted translate.
2. A page with fifty driven views rebuilds zero times while scrolling (the build effect
   counter is unchanged across a 2 s fling in the example, checked via the profiler panel).
3. `view()` progress is correct for elements above, inside, and below the viewport, for
   both axes, with and without insets (unit tests).
4. Keyframe evaluation with three stops produces the hold-then-fade shape (unit test on
   `opacity`).
5. Hover and pressed overrides still win over scroll keyframes (golden).
6. `scroll_progress` survives a rebuild that keeps the key and is dropped when the key goes.
7. Cached scroll content re-renders on the frame a driven child changes and blits on the
   frames it does not.

---

## 9. Risks and open questions

- **Content-layer cache pressure.** D8 bypasses all content caches on any timeline change.
  A page with a driven element in every scroll container re-renders all of them while any
  one scrolls. Acceptable for v1; the follow-up is a per-container dirty set fed by the
  driver.
- **Nested scrollers.** `Nearest` inside a horizontal carousel inside a vertical page
  resolves to the carousel. That is the CSS behaviour and the right default; `Root` and
  `Key` cover the rest.
- **Timeline on the container's own content.** A driven view that is itself a scroll
  container's content child reads its own translate; allowed, and the way to build a
  collapsing header that lives inside the scroller.
- **Smoothing.** Some effects want a spring between `t` and the style (a header that snaps
  open or closed). Out of scope; if wanted, `scroll_progress` becomes the target of a
  `Spring1D` channel with a `Transition`, and `t` exact is the `INSTANT` case.
- **Engine-managed scrolling** (`SCROLL_PHYSICS_PRIMITIVE_PLAN.md` Stage 2) moves the
  offset entry from the content child to the viewport. D5's lookup handles both; no change
  to this plan.

---

## 10. Out of scope (named, with the primitive they wait on)

- **`position: sticky` / pinning** — a layout primitive: the pinned element's translate
  equals the scroll position, not a lerp between fixed endpoints. Separate plan.
- **Layout-affecting keyframes** (`width_percent`, sizes) — need a scroll-driven relayout
  contract; rejected at the builder in v1.
- **Time-based `@keyframes` on a scroll timeline's `t`** — `KeyframeAnimation` gains
  `value_at(progress)` when a consumer needs typed (non-`StyleOverride`) outputs.
- **Scroll-driven `NodeTransform`** — `translation`, `subtree_scale`, and `opacity` in
  `StyleOverride` already cover parallax and fade at paint time; the transform substrate is
  reserved for presence and pan/zoom.
- **Web `scroll-timeline` on the DOM scroller** — the wasm target uses the same engine path;
  nothing browser-specific is needed.

---

## 11. References

- `src/layout/view_tree.rs:273, 1306, 2071, 2533, 2561, 3457, 3526` — offsets, sizes,
  lookups, cache bypass, effective style.
- `src/layout/interaction_state.rs:68, 393, 600` — the keyed state that survives rebuilds.
- `src/layout/view_tree_render.rs:765-852` — where the effective style becomes quads.
- `src/api/style/style_override.rs`, `style.rs:2653` — the animatable surface.
- `lumina-ui/src/app.rs:1741-2034`, `docs/reference/APP_RUNNER.md` — frame order.
- `lumina-ui/src/scroll_registry.rs:186-200` — the scrollbar thumb, the existing one-off.
- `docs/implementation_plans/SCROLL_PHYSICS_PRIMITIVE_PLAN.md:389-403` — north star.
- `docs/completed/NODE_TRANSFORM_PLAN.md`, `PER_VIEW_PRESENCE_AND_LAYOUT_ANIMATION_PLAN.md`
  — the "write a per-node value each frame, no rebuild" precedent.
- CSS Scroll-driven Animations, W3C Working Draft — `scroll()`, `view()`,
  `animation-range` semantics matched in §6.

---

## 12. As built (2026-09-10)

The design above is the record of intent; this section records where the code differs and
why, verified against the branch as merged.

**Names.** The axis enum is `TimelineAxis`, not `ScrollAxis`: lumina-ui already exports a
`ScrollAxis` (`Vertical | Horizontal | Both`) for its controllers, and a timeline has no
`Both`. Keyframes are a type, `ScrollKeyframes` (`new`, `to`, `frames`, `apply`), so the
sort, the `width_percent` rejection, and the interpolation live in one place with their
tests; `View::scroll_keyframes` and `scroll_style` construct it. Both fields on `View` are
`Option<Box<_>>` — most views carry neither.

**D9 was unnecessary.** `ViewTree::assign_auto_keys` keys every view without one, not only
interactive views (the inventory's claim was stale). A timeline-bearing view therefore
already has a stable key; `is_interactive()` is untouched and hit-test bubbling is
unchanged.

**Keyframe rule (D3 revised).** "A field absent from the later stop holds its earlier
value" made the plan's own Duo caption inert: `[(0, opacity 0 + translation 32), (1, ∅)]`
never returned to the built style, which the driven-versus-baked golden caught on its first
run. As built, a field a stop leaves out reads as the *built style's* value:
`from = base.apply_override(k_i, 1)`, `to = k_{i+1}.or(&StyleOverride::from_style(base))`,
`from.apply_override(&to, u)`. `StyleOverride::from_style` captures the absolute animatable
fields; the relative ones (`opacity`, `brightness`, `saturation`) scale the built value and
hold once set, which the rustdoc says.

**Missing primitive: `subtree_opacity`.** `Style::opacity` and `StyleOverride::opacity`
multiply the *background alpha* only (`quad.rs`, `style.rs` `apply_override`); group fade
existed solely as the runtime `NodeTransform.opacity` / `accumulated_opacity` cascade. A
caption's text could not fade through any style path, so the headline use case had no
primitive. Added `Style::subtree_opacity` and `StyleOverride::subtree_opacity`, mirroring
`subtree_scale`: lerped in `apply_override`, hashed, folded into `opacity_mult` for the
node's own primitives and into the children's `accumulated_opacity` in the clipped scene
walk (`view_tree_scene.rs`) and the clipped text walk (`view_tree_text.rs`). The fold reads
the *effective* style, so hover and scroll overrides cascade. Each primitive is dimmed on its
own (the non-lifted path); flattening a fading subtree into a `FadeLayer` remains the
`NodeTransform` route. The legacy `generate_animated_quads` / `generate_positioned_text`
paths do not fold node opacity today and were left as they are.

**Observed while there, not fixed:** the child recursion in every walk reads
`view.style.subtree_scale` (the built style), so a `subtree_scale` in a hover or scroll
override does not cascade to descendants. The example scales the hero with `scale()`, which
transforms the node's own quad, and the rustdoc for `scroll_style` shows the same.

**Geometry.** `ViewTree::get_bounds` folds every ancestor's current scroll translate into a
descendant's rect and finds the view by searching the whole tree. The driver has its own
`bounds_along_path` (same frame, O(depth) along `view_paths`) and derives the content-space
edge as *visible edge + the translate that actually moved the element*, decided by whether
the offset node is a proper ancestor (`is_proper_ancestor` on paths). That makes the
content child driving itself (§9) exact without a special case. The offset node is the
viewport if it holds a `scroll_offsets` entry, else the first direct child that does; an
untouched container has no entry and reads as scroll 0.

**Source resolution prefers a container that can scroll (D5 revised).** lumina-ui's runner
wraps every app root in an `Overflow::Scroll` viewport (`app-scroll-viewport`, for keyboard
reveal) whose content fits the window. With D5 as written, `Root` resolved to it and every
page-progress timeline read 0 — found on the example's first run. As built, `Nearest` and
`Root` consider only scroll ancestors whose content exceeds their extent on the timeline's
axis (`scrolls_along`), falling back to the plain nearest/farthest when none can, so an
unmeasured page still reads 0 rather than going inactive.

**Inactive timelines.** A source that resolves to no live container (no scroll ancestor, a
`Key` that is gone) clears the view's progress (`InteractionContext::clear_scroll_progress`)
so its keyframes stop applying and the built style renders — an inactive CSS timeline.

**Facade.** `drive_scroll_timelines` lives on `InteractionContext` (like
`update_presence_animations`), iterating the main tree and every overlay tree; lumina-ui
calls it at frame step 17 after `drive_bounds`. There is no separate overlay call: overlay
trees are driven by the same facade.

**Index.** `scroll_timeline_views` is rebuilt wherever `key_to_id` is repopulated
(`build_layout_tree`, `patch_subtree`, `rebuild_layout_tree_with_text`) by a full walk; the
walk is a pointer chase over the tree and the list is short.

**Tests.** 28 engine unit tests (`api::scroll_timeline`, `layout::scroll_timeline`) cover
§6 for every `ViewRange`, insets, sub-ranges, easing, the container-with-nothing-to-scroll
case, keyframe interpolation and clamping, the omitted-field rule, `width_percent`
rejection, resolution against a laid-out tree, the content child driving itself, keyed and
horizontal sources, a view with no scroll ancestor, precedence below hover, `state_changed`
discipline, and survival across a rebuild with pruning. Goldens in
`tests/golden/scroll_timeline/`: `view_entry_midway` (asserted byte-identical to the same
tree with the interpolated style baked in — acceptance criterion 1), `scroll_root_quarter`,
`hover_wins_over_keyframes`. The content-layer cache criterion (7) is covered at the
`state_changed` level by the unit tests; a fragment-level assertion needs a stats surface the
cache does not expose.

**Example.** `lumina-ui/examples/scroll_story.rs` with its scene in
`src/example_scenes/scroll_story.rs` (smoke-tested): a gradient hero that shrinks and fades
over the first quarter of the page (the plan's progressive blur is left out: layer filters
inside a scroll container are dropped by the layer-target renderer, the deferred slice 5 of
`FILTER_OVER_BACKDROP`); a title that lifts away; three
sections entering with `ViewRange::Entry` over 70% of their passage; a horizontal card row
whose cards drift and dim across the *carousel* (`Nearest` inside a nested scroller); and a
four-dot navigation outside the scroller that fills by `ScrollSource::Key` sub-ranges. A
build counter in the corner shows the page rebuilds zero times while scrolling — with the
scrollbars hidden, because a scroll_view's bar fade runs through a signal and rebuilds the
tree on every tick it is fading (a pre-existing lumina-ui behaviour, not a timeline cost).
The dot navigation carries `z_index(1.0)`: a cached scroll container's texture is blitted in
the z-band its view falls in (`docs/completed/SCROLL_BLIT_Z_BAND_PLAN.md`), so chrome lifted
above the page paints over the blit and chrome at the page's z stays beneath it.
