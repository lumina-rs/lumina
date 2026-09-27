# Continuous Layout Plan

> **Status:** PROPOSED (2026-09-26).
>
> **Problem:** a change that resizes a pane cannot move as one thing. The
> engine animates positions (FLIP), entrances and exits (presence), and
> flights between trees (shared elements), but a laid-out *size* snaps, so
> everything that reflows into the pane's room snaps with it. Content that
> is fitted to a pane snaps twice, because its fit is computed from a size
> measured after layout and lands a frame late. The continuity detector
> measured both on the glass workshop's inspector minify, and found two
> more causes of the same failure elsewhere: the image viewer swaps its
> panes instantly beside the photograph's flight, and generated widget keys
> give different views the same identity.
>
> **Solution:** two engine primitives, **size transitions** (a view's
> laid-out size springs to its new value and the tree re-lays out every
> frame on the way) and **content fit** (a container scales and centres its
> content in the same layout pass that sizes the container), then the
> consumers rebuilt on them. Generated keys follow structure instead of
> call order.
>
> **Acceptance:** `check_continuity` reports nothing under *snap beside
> motion* for the workshop's minify and expand, `split_view`'s double-click
> collapse and restore, and the image viewer's open and close.
>
> **Repos:** lumina (both primitives, key assignment), lumina-ui
> (`split_view`, the workshop, the viewer, generated keys).

---

## What the detector measured

The glass workshop's minify, recorded live (`CONTINUITY_DETECTOR_PLAN.md`):

```
instant (7):
  Slider "Split view divider" (…)  disappeared  [636,0 4×720] → —  frame 2
  View __0  disappeared  [0,0 636×720] → —  frame 2
  View __1  appeared  — → [981,8 111×30]  frame 2
  View __2  disappeared  [640,0 460×720] → —  frame 2
  tooltip-2  moved  [1062,16 22×22] → [1066,12 22×22]  frame 2
  workshop-canvas  resized  [0,0 636×720] → [0,0 1100×720]  frame 2
  View workshop-canvas/0  moved, rescaled  [24,112 400×300] → [139,24 400×300]  frame 3
```

The image viewer's open, library tile to detail:

```
snap beside motion (4):
  detail  appeared  — → [0,40 1100×720]  frame 3
  library  disappeared  [0,40 1100×720] → —  frame 3
  toolbar-overflow-0  disappeared  [0,0 1100×40] → —  frame 3
  toolbar-overflow-1  appeared  — → [0,0 1100×40]  frame 3
```

Four causes, one section each below:

| Finding | Cause | Section |
|---|---|---|
| The canvas widens in one frame | A laid-out size cannot animate | 1. Size transitions |
| The glass re-fits a frame after the canvas | The fit is measured after layout and fed back | 2. Content fit |
| The viewer's grid and bar vanish beside the flight | The panes share one key, so their swap is instant | 4. The image viewer |
| `tooltip-2` is two buttons | Generated keys count calls, not structure | 5. Generated keys |

Section 3 rebuilds the workshop's minify on 1 and 2.

---

## 1. Size transitions

### Today

A view animates between its style and a *value* override on a 0–1 spring
(`View::value_style`), and `ViewTree::apply_value_overrides_to_layout`
writes the interpolated style into the view's Taffy node before a second
layout pass (`renderer.rs`, `layout_view_tree`). Only `width_percent`
reaches layout, and the progress bar's fill is the only user. It proves the
frame loop can re-lay out a tree every frame for an animated size; it is
not a size transition, because the author has to express the change as a
position between two fixed styles instead of just setting the new size.

FLIP (`animate_children` with `ChildAnimation::layout`) moves a box to its
new position through a `NodeTransform` and never resizes it.

### The primitive

```rust
impl View {
    /// This view's laid-out size moves to a new value on a spring instead of
    /// jumping, and the views that reflow around it move with it.
    /// Uses the ambient motion profile.
    pub fn animate_size(self) -> Self;
    /// As `animate_size`, on a spring of its own.
    pub fn size_transition(self, transition: Transition) -> Self;
}
```

**What springs is the resolved size, in pixels, not the authored style.**
A split pane is `width_percent(ratio * 100)`, a sidebar is a fixed width,
a detail pane is `flex_grow(1)`: every one of them resolves to pixels, and
pixels are the one unit every pair of endpoints shares. So a transition
between `width_percent(60)` and `width(0)` needs no rule for mixing units.

**Per frame, while any size spring in the tree is active:**

1. Lay the tree out as authored (the *natural* pass). Each animating view's
   natural size is its spring's target; a target that moved since the last
   frame (a window resize mid-animation) retargets the spring from where it
   is, as every spring in the engine does.
2. Tick each spring by the frame's `dt`.
3. Override each animating view's Taffy style with its spring's current size
   (`width`/`height` in pixels, `flex_grow` and `flex_shrink` 0 so the
   override is the size it gets), and lay out again (the *animated* pass).
   Siblings that flex fill the rest, so they reflow continuously.
4. When a spring settles, drop its override; the next frame's natural pass
   and the settled size agree, so the release is seamless.

A frame with no active spring does one pass, as today. The existing
value-override pass folds into this one, since it is the same two-pass
shape; `value_style`'s `width_percent` becomes a size transition on the
fill, and `apply_value_overrides_to_layout` is deleted.

**Where it starts.** A view that opts in records its natural size every
frame. When a rebuild or resize changes it by more than half a pixel, a
spring starts from the recorded size. The first frame a view exists has no
recorded size, so it appears at its natural size: arriving is presence's
job, not this one's.

**Frame order.** The springs tick inside the layout step, between the two
passes, so a size and everything derived from it (the fit below, scroll
extents, presence's bounds) are current in the same frame. `APP_RUNNER.md`
records it with the reason, in the same commit.

**Direct manipulation stays direct.** A divider being dragged must track the
pointer, so a view opts in only while nothing is dragging it: `split_view`
builds its panes with `animate_size()` except during a divider drag. The
guideline's exemption for direct manipulation is a build decision, not
engine policy.

**Reduced motion** completes every size spring at once, as it completes
every other.

**Cost.** Two layout passes per animating frame, for the length of the
spring (about 0.3 s), and one otherwise. The first build step measures one
layout pass of the workshop's tree (its heaviest: a few hundred views) in
the frame profiler; if two passes do not fit a 120 Hz frame with room to
spare, the second pass is limited to the animating view's parent chain
before anything else is built on it.

### Must be decided before building: size transitions and FLIP

Presence reconciles every frame against laid-out bounds and FLIPs any keyed
child whose position moved (`presence.rs`, `reconcile_presence`). A size
transition moves its siblings a little every frame by design, so FLIP
would chase each of those moves with a spring of its own, trailing behind
the reflow it is meant to smooth.

**Recommendation:** presence reconciles against the **natural** pass. A
size transition's reflow is then invisible to FLIP (the natural layout of a
sibling does not move while its neighbour animates), and a genuine rebuild
that moves a child still FLIPs from where the natural layout had it. The
painted position of a FLIP'd child is its animated-pass box plus its FLIP
offset, which composes correctly because the offset is relative.

The alternative, suspending FLIP detection for siblings of an animating
view, loses real moves that happen during the animation, and was rejected.

---

## 2. Content fit

### Today

The workshop's canvas scales a fixed-size scene (`SCENE_W × SCENE_H`) to
its pane and centres it. The pane's size is known only after layout, so an
`after_layout` callback writes it into `canvas_pane`, and the next build
computes the scale and the centring offset from it (`canvas.rs`, `canvas`).
Every change of pane size is therefore painted one frame at the old fit.
With a size transition driving the pane, the glass would trail the pane's
edge by a frame for the whole animation: continuous, but visibly behind.

### The primitive

```rust
/// How a container places each child inside its box.
pub enum ContentFit {
    /// Scale uniformly to the largest size that fits entirely, centred.
    Contain,
    /// Scale uniformly to the smallest size that covers the box, centred.
    Cover,
    /// Paint at a fixed scale, centred. A zoom level.
    Scale(f32),
}

impl Style {
    pub fn content_fit(self, fit: ContentFit) -> Self;
}
```

**Children keep their own size.** Each child of a `content_fit` container
is laid out at its own size at the container's origin, as an absolutely
positioned child is; the container's size comes from its own layout. After
layout, a pass computes each child's fit (a scale and a centring offset)
from the two boxes, in the same layout step, so the fit is current in the
frame the container's size is.

**The fit is a composed transform.** It is stored per view beside the
layout, and `ViewTree::render_node_transform` composes it with the app's
`NodeTransform`, the way it already composes a morph's hide. Every render
walk reads `render_node_transform`, so every walk paints the fit with no
change. `place()` reads `render_node_transform` instead of the app's slot,
so hit testing, `get_rendered_bounds` and the painted-region walk agree with
what is painted, which is the invariant `place()` exists for.

**Why not `subtree_scale` resolved in layout.** `subtree_scale` is read by
eleven sites across the scene, render and text walks, and none of them
expects it to depend on layout. A composed node transform reaches all of
them through the one function they already call.

**Pointer input in fitted content.** Handlers inside fitted content receive
coordinates in their own units: `place()` folds the fit, and local
coordinates are derived from `place()`. The workshop's move handlers divide
pointer deltas by the zoom they were built with; they read the painted scale
from the event instead. *To verify before building: that drag deltas are
delivered in local units, or add that to the drag event.*

---

## 3. The workshop's minify, rebuilt

With both primitives:

- **The split view stays in the tree.** Minifying sets `split_ratio`'s
  target to fully collapsed; the panes carry `animate_size()`, so the canvas
  widens and the inspector narrows together on one spring. The split ratio
  the user left is kept apart from the collapse, so expanding returns to it.
- **The inspector's content keeps its width while its pane narrows**, and
  the pane clips it: the inspector reads as sliding under the canvas's
  edge, the way an inspector closes on the Mac, instead of reflowing into a
  narrowing column.
- **The pill enters and leaves with presence** (a scale and fade from its
  corner), on the same spring.
- **The canvas is a `content_fit` container.** `Zoom::Fit` is
  `ContentFit::Contain` and a fixed zoom is `ContentFit::Scale(z)`.
  `canvas_pane`, its `after_layout` callback and the centring arithmetic are
  deleted.

**The panel-to-pill morph is dropped.** A shared-element morph flies a view
out of a tree it leaves; here the pane does not leave, it narrows, so the
morph has no endpoint to fly from. A narrowing pane beside a widening
canvas is also the more honest motion: it says where the inspector went.

**Acceptance:** `check_continuity` on minify and on expand reports nothing
under *snap beside motion*.

---

## 4. The image viewer

The library and the detail pane share one key, `viewer-pane`, so the row's
presence animation treats them as one child and their swap is instant
(`image_viewer/mod.rs`). The comment there gives the reason: a pane with
its own key would slide out from under the info panel. The consequence the
comment does not mention is that the grid disappears on the frame the
photograph starts to fly, while the photograph is still at its tile. The
toolbar is one bar per state, and it swaps on the same frame.

**The panes get their own keys and a fade of their own.** `library` and
`detail` become keyed children of the row with a per-child
`transition_in`/`transition_out` of a fade and no slide, overriding the
row's slide, which stays for the info panel. The grid fades out behind the
flight as the detail pane fades in, and the hero, lifted above both, is the
thing that moves. The fade runs on the hero's spring, so the three arrive
together.

**The bar's contents cross-fade; the bar does not.** The bar is one view
with a stable key, and the per-state item groups inside it are keyed
children that fade in and out. The bar's background and height do not
change between the states, so nothing about the bar itself should move.

*To verify before building:* that a fading exit ghost composites under a
flying hero (both are in the band order the shared-element plan fixed:
ghosts in their own z, morphs above both screens), and that the detail pane
paints an opaque ground, or the cross-fade shows the window through the
middle.

**Acceptance:** `check_continuity` on open and on close reports nothing
under *snap beside motion*.

---

## 5. Generated keys

Widgets that need a key and were not given one generate it from a per-build
counter: `generate_widget_key` and `generate_overlay_key` both number calls
in build order within a scope (`slider-0`, `tooltip-2`). The number means
"the third tooltip built this frame". Any conditional widget built earlier
in the frame renumbers every one after it, so a different widget inherits
the key, and with it everything the engine keeps per key: hover and press
springs, a tooltip's open state and delay, an overlay's registration, and
the continuity detector's identity. The workshop's minify shows it: the
inspector's minify button and the pill's expand button are different
buttons, both `tooltip-2`.

A counter is the same mistake `ToolbarOverflow` avoided on purpose (its
comment: "a build counter is the wrong source: it restarts every frame"),
and the same one lumina's own auto-keys make at a larger scale: an auto-key
is a path from the root, so a wrapper added anywhere above a view renames
it.

**Direction:** keys that no author declared follow structure from the
nearest key an author did declare. For lumina's auto-keys that is the rule
the continuity detector already adopted (`workshop-canvas/0/1`), moved into
`assign_auto_keys`: the path restarts at every declared key, so it survives
every change outside that key's subtree. Widget-generated keys stop being
declared keys: a widget that needs identity asks for the view's structural
key after the rebuild instead of numbering itself during it.

*To resolve before building, and the reason this section is a direction and
not a design:* overlay registrations are matched across frames by the key
the widget generates during the build, before the tree it will sit in
exists (`overlay/registration.rs`). Moving them to structural keys means
registration either happens after `set_root` assigns keys, or registers
against a placeholder the tree resolves. Which one fits the resolver is
decided from the resolver's code, in its own plan, before any of this is
changed.

---

## Order

1. Size transitions, with the FLIP decision above settled first, and the
   value-override pass folded in. Tests: a spring from a percentage to a
   pixel size; a retarget mid-flight; siblings that flex reflow every
   frame; a FLIP'd child is not chased by the reflow; reduced motion is
   instant.
2. Content fit. Tests: contain, cover and scale against the painted-region
   walk and `get_rendered_bounds`; a hit on fitted content lands on the
   painted child; the fit is current in the frame its container resizes.
3. `split_view` and the workshop (section 3), each checked with
   `check_continuity` against the acceptance above, and a golden of the
   workshop mid-collapse.
4. The image viewer (section 4), checked the same way.
5. Generated keys (section 5): its own plan, from the resolver question.
