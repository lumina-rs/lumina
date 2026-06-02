# Overlay Exit Animation (resolver-driven overlays)

> **Status:** **Proposed** (engine-owned). Companion to
> [`SCREEN_TRANSITION_PLAN.md`](SCREEN_TRANSITION_PLAN.md) and lumina-ui
> `docs/NAVIGATION_PLAN.md` (→ "Deferred — Presentation exit animation"). This is
> the smaller, self-contained half of the remaining navigation/presentation
> runtime work; the larger half is
> [`INTERACTIVE_GESTURE_TRANSITION_PLAN.md`](INTERACTIVE_GESTURE_TRANSITION_PLAN.md).
>
> **Problem:** resolver-driven overlays (sheets, drawers, modals, dropdowns,
> context menus, tooltips) animate on *entry* but vanish *instantly* on dismiss.
> The exit-animation machinery already exists — it is only wired to the *manual*
> `close_overlay` path, not to the resolver's declare/undeclare lifecycle.
>
> **Solution:** generalize the existing `is_closing` exit lifecycle to
> resolver-managed overlays. When a resolver-owned overlay goes undeclared,
> mark it closing and retain it (with its last-built tree) so its
> `exit_transition` plays, then remove it when the spring settles — instead of
> dropping it the same frame. One reconciliation change in the engine fixes
> *every* resolver overlay uniformly; lumina-ui contributes only a reduced-motion
> refinement and a parity-doc flip.

---

## Problem statement

### What dismisses today, and how it vanishes

Resolver-driven overlays are rebuilt every frame from their registrations.
`OverlayResolver::resolve()` returns a `Vec<OverlayLayer>` for every overlay that
is currently declared (its `visible` signal is `true`).
`ViewTree::compute_layout_with_text` (`src/layout/view_tree.rs:1156`) then
reconciles that list against the live overlays (`view_tree.rs:1191-1205`):

```rust
// view_tree.rs (as built)
let active_keys: HashSet<String> = layers.iter().map(|l| l.key.clone()).collect();

// Remove stale resolver-managed overlays (preserve manually-set ones)
self.overlays.retain(|o| {
    active_keys.contains(&o.key) || !self.resolver_overlay_keys.contains(&o.key)
});

self.resolver_overlay_keys = active_keys;
for layer in layers { self.set_overlay(layer); }
```

When a presentation's `visible` flips `false`, lumina-ui's `resolve_presentation`
returns `None`, the key drops out of `active_keys`, and the `retain` **removes the
layer that very frame** — before any exit can play.

### Why entry animates but exit does not

Entry works because the per-frame rebuild *preserves* animation state.
`set_overlay` (`view_tree.rs:2857`) migrates `animation_spring`,
`animation_progress`, and `is_closing` from the prior same-key layer onto the
freshly-built one, and `update_overlay_animations` (`view_tree.rs:2561`) springs
`animation_progress` toward `1.0`:

```rust
// update_overlay_animations (as built)
for overlay in &mut self.overlays {
    if overlay.is_closing { overlay.animation_spring.set_target(0.0); }
    else                  { overlay.animation_spring.set_target(1.0); }
    if overlay.animation_spring.update(dt) { any_animating = true; }
    overlay.animation_progress = overlay.animation_spring.current;
}
// Remove overlays that finished closing
self.overlays.retain(|o| !(o.is_closing && o.animation_progress < 0.01));
```

The exit path is *already implemented here* — spring to `0.0` while `is_closing`,
remove once settled. The only thing missing is that **`is_closing` is set in
exactly one place**, the *manual* `close_overlay` (`view_tree.rs:2919`):

```rust
pub fn close_overlay(&mut self, key: &str) -> bool {
    if let Some(overlay) = self.overlays.iter_mut().find(|o| o.key == key)
        && !overlay.is_closing
    { overlay.is_closing = true; return true; }
    false
}
```

Resolver overlays never travel `close_overlay`; they are dropped by the `retain`
above. So entry animates and exit is instant — a visible asymmetry.

### Why it matters

Every competitor animates dismissal: an iOS sheet slides back down, a drawer
slides out to its edge, a dialog fades and scales away. An overlay that *slides
in* and then *blinks out* reads as a bug, not a style choice. Per the project's
CSS-parity north star, dismissal animation is parity, not polish — and it is the
only piece of the Presentation layer that does not yet match the prior art it was
designed against.

---

## What we build on (no new animation machinery)

Everything the exit needs already exists; this plan only changes *when*
`is_closing` is set.

- **`is_closing` + the closing spring** (`view_tree.rs:2561-2586`) — targets
  `0.0` and removes the layer once `animation_progress < 0.01`. Reused verbatim.
- **`set_overlay` state migration** (`view_tree.rs:2857-2890`) — carries
  `animation_spring` / `animation_progress` / `is_closing` across the per-frame
  rebuild. This is what lets a *closing* layer keep animating across rebuilds.
- **`OverlayLayer::exit_transition`** (`src/layout/overlay.rs:425`,
  `Option<OverlayTransition>`, default `None`) and **`current_transition`**
  (`overlay.rs:626`):

  ```rust
  pub fn current_transition(&self) -> &OverlayTransition {
      if self.is_closing { self.exit_transition.as_ref().unwrap_or(&self.entry_transition) }
      else               { &self.entry_transition }
  }
  ```

  The exit shape is already honored — defaulting to the entry shape traversed
  backward (spring `1 → 0`). An asymmetric exit is a per-layer override, not a new
  field.
- **`resolver_overlay_keys`** (`view_tree.rs:302`) — the set of keys the resolver
  owns, already tracked. It is the discriminator between "resolver overlay that
  went undeclared" (exit-animate) and "manually-managed overlay" (leave alone).

The new code is a handful of lines in one reconciliation block. No new type, no
new spring, no new tick.

---

## The two routes (and why route 1)

The NAVIGATION_PLAN names two routes for this follow-up. They are not equal.

**Route 1 — engine: generalize `is_closing` to resolver overlays (recommended).**
When a resolver-owned key goes undeclared, mark the existing layer `is_closing`
and retain it (with its last-built tree) instead of dropping it; let
`update_overlay_animations` play the exit and remove it on settle. One change,
in the single drop site, fixes **every** resolver overlay at once —
sheet, drawer, modal, dropdown, context menu, tooltip — because they all flow
through the same reconciliation.

**Route 2 — lumina-ui: route presentations through `close_overlay` (rejected).**
Have lumina-ui watch each presentation's `visible` signal with an `Effect` and
call `tree.close_overlay(key)` on the falling edge, reusing the manual exit path.
Rejected for two reasons:

1. **Two lifecycles for one overlay.** The resolver *adds* the layer via
   `resolve()`; a parallel effect would *remove* it via `close_overlay`. Two
   sources of truth for one layer's existence is exactly the kind of split the
   single-resolver design (NAVIGATION_PLAN §4 "one resolver code path") was built
   to avoid.
2. **It races on the key.** The effect fires on the signal edge, but the
   resolver runs during layout; ordering the "begin close" against the frame
   where `resolve_presentation` first returns `None` is fragile, and a missed
   ordering either double-removes or leaves a stuck layer. Route 1 has no race:
   the undeclare *is* the close trigger, observed in the same pass that would
   have dropped it.

Route 1 is also strictly more general (it covers overlays lumina-ui doesn't
own), and it is confirmed viable below.

### Confirmation that route 1 is viable

- The drop is a single site (`view_tree.rs:1195`); there is exactly one place to
  change behavior.
- A retained closing layer keeps its **last-built tree**: once `visible` is
  `false`, `resolve_presentation` returns `None`, so no new layer arrives for that
  key and `set_overlay` never rebuilds it. Its tree is frozen at the last visible
  build — precisely what an exit needs (the content closure *cannot* re-run with
  `visible == false`).
- The closing spring and removal already exist (`update_overlay_animations`).
- The exit transform already exists (`current_transition`).

Nothing is missing; the machinery is simply gated behind the wrong trigger.

---

## Design

The entire engine change is in the reconciliation block of
`compute_layout_with_text` (`view_tree.rs:1191-1205`). Three sub-changes,
replacing the current `retain`:

1. **Mark-closing on undeclare.** A resolver-owned overlay
   (`resolver_overlay_keys.contains(key)`) whose key is no longer in
   `active_keys`, and is not already closing → set `is_closing = true`. It is
   *not* dropped; it keeps its frozen tree and begins its exit.

2. **Cancel-close on re-declare.** An overlay that *is* closing but whose key
   reappears in `active_keys` (the presentation was re-shown mid-exit) → set
   `is_closing = false`, so `update_overlay_animations` reverses the spring from
   its current mid-exit `animation_progress` back to `1.0` (a smooth reopen, not a
   jump). This runs *before* the `set_overlay` loop so the migrated `is_closing`
   is already correct.

3. **Retain closing overlays.** The `retain` predicate keeps a resolver overlay
   mid-exit even though its key is gone from `active_keys`; settled exits are
   removed by `update_overlay_animations` as before.

```rust
// view_tree.rs — replaces the current active_keys / retain / assign block.
let active_keys: HashSet<String> = layers.iter().map(|l| l.key.clone()).collect();

// Reconcile the closing set. A resolver-owned overlay that just went
// undeclared begins its exit (kept, with its last-built tree frozen) rather
// than being dropped; one that re-appears mid-exit cancels its close and
// springs back open. Disjoint field borrows: `was_resolver` borrows
// `resolver_overlay_keys`, the loop borrows `overlays`.
let was_resolver = &self.resolver_overlay_keys;
for o in self.overlays.iter_mut() {
    let declared = active_keys.contains(&o.key);
    if was_resolver.contains(&o.key) && !declared && !o.is_closing {
        o.is_closing = true;            // undeclared → exit-animate
    } else if o.is_closing && declared {
        o.is_closing = false;           // re-shown mid-exit → reverse to open
    }
}

// Keep declared overlays, in-flight exits, and manually-managed overlays.
// Settled exits are removed by `update_overlay_animations`
// (`is_closing && animation_progress < 0.01`).
self.overlays.retain(|o| {
    active_keys.contains(&o.key) || o.is_closing || !was_resolver.contains(&o.key)
});

self.resolver_overlay_keys = active_keys;
for layer in layers { self.set_overlay(layer); }
```

**`set_overlay` needs no change.** For a re-shown key, sub-change 2 clears
`is_closing` on the existing layer *before* the `set_overlay` loop migrates it,
so the freshly-built layer inherits `is_closing == false` plus the mid-exit
spring/progress — i.e. it reverses smoothly. For a normal entry the migration is
unchanged.

**`update_overlay_animations` needs no change.** It already targets `0.0` while
closing and removes on settle.

**`exit_transition` is honored for free** via `current_transition`. A
presentation that wants an asymmetric exit (e.g. a sheet that slides down faster
than it slid up) sets `exit_transition` on its `OverlayLayer` in
`resolve_presentation`; otherwise the entry shape reverses.

### Reduced motion (the lumina-ui half)

This is the one place lumina-ui must change, and it is a *fix*, not just a flip.

Today `resolve_presentation` (lumina-ui `src/overlay/resolver.rs`) collapses the
**entry** transition to identity under `reduce_motion()` but leaves the spring at
its normal stiffness (`300` for sheets/drawers/fullscreen, `700` for modals).
With engine exit animation now live, that combination would make a reduced-motion
*dismiss* run the spring `1 → 0` over its full duration with an identity
transform — the overlay would sit fully visible and then pop out a quarter-second
later. That is **worse** than today's instant removal.

Fix: under `reduce_motion()`, configure the presentation layer's spring as
`Transition::INSTANT`. `INSTANT`'s stiffness is `15800` (`src/api/transition.rs`),
which crosses the `> 5000` snap threshold in `Spring1D::update`
(`src/math/spring.rs:326`) — the spring jumps straight to its target in a single
update. So **both** directions become instant: entry snaps `0 → 1`, exit snaps
`1 → 0` and removes next tick. Flash-free (the snap reaches identity immediately),
symmetric, and it reuses the existing INSTANT path rather than adding a special
case.

```rust
// resolve_presentation, under reduce_motion(): make BOTH entry and exit instant.
let (stiffness, damping) = if crate::reduce_motion() {
    (Transition::INSTANT.stiffness, Transition::INSTANT.damping)
} else {
    (stiffness, 1.0)   // per-style: 300 sheet/drawer/fullscreen, 700 modal
};
// ...layer.spring_config(stiffness, damping)
```

The existing identity-entry-transition treatment can stay as belt-and-suspenders
for the first entry frame, or be dropped (the snap reaches identity on the first
update either way). Keeping it costs nothing and guarantees no away-state flash
on the very first frame before the first `update`.

### `on_dismiss` and focus timing

- **`on_dismiss(UserDismissReason)` fires at exit *start*, unchanged.** It is a
  lumina-ui concern, fired when the dismiss is triggered (backdrop tap, Escape,
  programmatic `visible.set(false)`), *before* the engine plays the exit. The
  engine change does not touch it.
- **Focus returns to the trigger when the layer is finally removed** (exit
  settled) — the same behavior as today, deferred by the exit duration, and
  instant under reduced motion. This is correct (iOS returns focus after the sheet
  finishes dismissing) but is a behavior change worth a test.

---

## Edge cases

- **Stacked overlays exit independently.** Each layer owns its spring /
  `is_closing`; dismissing the top sheet over a still-open modal marks only the
  top closing. (Per-layer state — falls out of the design.)
- **Dismiss during entry.** An overlay still animating *in* (progress `0.6`) that
  is dismissed → `is_closing = true` → spring reverses `0.6 → 0` → removed. No
  jump.
- **Re-show during exit.** Handled by sub-change 2 (cancel-close): the spring
  reverses from its current progress back to `1.0`.
- **Manual overlays are untouched.** `!was_resolver.contains(key)` keeps them out
  of the closing reconciliation; `close_overlay` remains their exit trigger.
- **Dropdowns / context menus / tooltips now fade out too.** This is desirable
  (matches CSS/native), but it *is* a behavior change for overlays that currently
  blink out. Two of them have their own snap expectations — a tooltip that should
  vanish the instant the pointer leaves, for instance. Confirm visually; if any
  should stay instant, give it an `exit_transition` of identity + an INSTANT
  spring (same mechanism as reduced motion) rather than special-casing the engine.

---

## Boundary: lumina vs lumina-ui

**lumina owns** (this plan): the reconciliation change in
`compute_layout_with_text` — mark-closing on undeclare, cancel-close on
re-declare, retain closing overlays. That is the whole engine change. The exit
spring, removal, and `current_transition` already exist.

**lumina-ui owns**: the reduced-motion INSTANT-spring refinement in
`resolve_presentation`; the NAVIGATION_PLAN parity flip (move "Deferred —
Presentation exit animation" to as-built); and, optionally, per-style
`exit_transition` overrides if any presentation wants an asymmetric exit (not
required for parity).

---

## Test surface

- **Engine unit — closing-set reconciliation** (no GPU). With a stub resolver
  that declares key `"s"` then stops declaring it: assert that the frame after
  undeclare the overlay is still present with `is_closing == true` (not dropped);
  that after `update_overlay_animations` runs to settle, the overlay count drops
  to `0`; and that re-declaring `"s"` mid-exit clears `is_closing` and keeps the
  layer. This is the core behavioral proof and runs in milliseconds.
- **Engine unit — stacked independence.** Two declared keys; stop declaring one;
  assert the other is untouched (`is_closing == false`, still present) and the
  dropped one is closing.
- **Engine unit — exit reuses entry when `exit_transition` is `None`**; uses
  `exit_transition` when set (`current_transition` already covered, but assert the
  closing branch).
- **Golden — mid-exit frame.** A sheet at `progress ≈ 0.5` sliding down renders
  correctly (headless animation dump; `tests/visual/animations.rs` style).
- **lumina-ui unit — reduced motion is instant.** With `reduce_motion()` set, the
  presentation layer's spring stiffness is `INSTANT`, so after a single
  `update_overlay_animations` post-dismiss the overlay is removed (count `0`).
- **Visual — `navigation_demo`** (`cargo run --example navigation_demo --features
  overlays`): dismiss the sheet, drawer, and modal — each animates out; with
  reduced motion each removes instantly.

---

## Phasing

- **Phase 1 — engine reconciliation.** The mark-closing / cancel-close / retain
  change plus the engine unit tests. Independently testable with a stub resolver;
  no lumina-ui needed. This alone makes every resolver overlay exit-animate.
- **Phase 2 — lumina-ui reduced motion + docs.** The INSTANT-spring refinement in
  `resolve_presentation`, the reduced-motion unit test, the mid-exit golden, the
  `navigation_demo` visual check, and the NAVIGATION_PLAN parity flip.

---

## Key decision to call out

**Engine `is_closing` generalization (route 1) vs lumina-ui manual-close routing
(route 2).** Recommended: **route 1.** It is confirmed viable, fixes every
resolver overlay in one change, and avoids a second overlay lifecycle. Route 2 is
rejected (two sources of truth for one layer; ordering race on the undeclare
frame). No blocker found for route 1.
