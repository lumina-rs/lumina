# Continuous Layout Plan

> **Status:** IN PROGRESS. Step 1 (size transitions, 2026-09-26) and Step 2
> (`ContentFit` + `PointerEvent::scale`, 2026-12-23) are built; `split_view`
> uses size transitions and `glass_workshop` canvas uses `ContentFit`. Steps 3–5
> are open.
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

Built: `src/layout/size_transition.rs`, driven by
`InteractionContext::layout_frame`, which `Renderer::layout_view_tree` and
`HeadlessContext::layout_view_tree` both call, so a headless test steps a tree
through the frame the app runs.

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

### Per frame

1. **Natural.** The tree as written. Each animating view's natural size is
   its spring's target; a target that moves while the spring runs (a window
   resize mid-animation) retargets it from where it is.
2. **Held**, only while a spring runs and the tree has children that FLIP:
   the tree as written, with every animating view at the size it was painted
   last frame. Presence detects moves against this pass (below).
3. **Animated**, only while a spring runs. The springs tick by the frame's
   `dt`; each animating view's Taffy style is pinned to its spring's size on
   the axes still moving (size, minimum and maximum alike, so neither flexing
   nor a declared bound moves it), and the tree is laid out again. Siblings
   that flex fill the rest, so they reflow continuously. A pin is restored
   right after its pass, so between frames the layout tree holds the styles
   as written.

When a spring lands its pin is gone and the next natural pass is the landed
size. A frame with no spring in flight does one pass.

The value-override pass this replaces is deleted with
`ViewTree::apply_value_overrides_to_layout` and `StyleOverride::width_percent`:
`value_style` is visual and never reaches layout. The progress bar's fill is a
`width_percent` fill with `animate_size()`, and its `.signal()` hook, which
existed only to feed the value pass, is gone.

### Where a spring starts

A view that opts in records its natural size every frame. A change of more
than half a pixel starts a spring from the recorded size, with two
exceptions, both direct manipulation:

- **The viewport moved it.** A window being resized is being dragged; the
  views that fill it track its edge. A spring already in flight still
  retargets.
- **The view opted out** (`split_view` while its divider is dragged: it
  builds its panes without `animate_size()` for the length of the drag). An
  opted-out view keeps its record, landed at its natural size, so the first
  change after the drag moves from where the drag left it.

The first frame a view exists has no record, so it appears at its natural
size: arriving is presence's job. Reduced motion lands every spring at once.

Springs are kept on the `ViewTree` they size, by view key, like presence's
exit ghosts: each layout drops the records of views that left the tree, and
two trees sharing one renderer never touch each other's springs. They apply
to the main tree; overlay content lays out as written.

### Size transitions and FLIP

Presence reconciles every frame against laid-out bounds and FLIPs any keyed
child whose position moved (`presence.rs`, `reconcile_presence`). A size
transition moves its siblings a little every frame by design, so reconciling
against the painted layout would FLIP each of those moves and glide behind
the reflow.

Reconciling against the natural pass, this plan's first recommendation,
fails on the frame a size changes: every sibling after the view jumps by the
whole change in the natural layout while the animated layout has barely
begun to move it, so the FLIP offset is added on top of the reflow and the
sibling is painted a full step away. (`a_flipped_child_is_not_chased_by_the_reflow`
fails under that rule.)

**Presence detects moves against the held pass** and records the painted
box. The held pass differs from last frame's painted layout by exactly what a
rebuild or a resize moved, which is what FLIP smooths; on a frame where only
the springs moved it *is* last frame's painted layout, so nothing moves. A
real move during a size transition (a row inserted above a growing one) still
glides from where the child was painted.

### Frame order

The springs tick inside the layout step, between the passes, so a size and
everything derived from it (overlays anchored to it, presence's bounds, scroll
extents, `after_layout`) are current in the frame that paints them.
lumina-ui's `APP_RUNNER.md` records it with the reason.

### Cost

One layout pass of the glass workshop's full tree (186 views, overlays
included) is 46 µs in a release build and 0.44 ms in a debug build; three
passes fit a 120 Hz frame many times over, so the passes cover the whole
tree.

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
from the event instead.

### Checked against the code (2026-09-26)

- **Pointer events carry no scale.** Dispatch (`view_tree_events.rs`, where
  `local_x` is set) makes `local_x`/`local_y` and `view_width`/`view_height`
  painted pixels, from `get_rendered_bounds`; `x`/`y` are window
  coordinates. So a `PointerEvent::scale` (painted px per local unit, from
  the same `place()` frame) is part of this step. `local_*` and `view_*`
  stay as they are: they agree with each other, so ratio-based widgets
  (sliders, the split divider) are already right under scale.
- **The workshop's fit is not a bare `Contain`.** `zoom_factor`
  (`canvas.rs`) fits the pane minus `2 × FIT_MARGIN` and minus the
  `CHROME_STRIP`, clamped to `[0.25, 4.0]`. `Contain`/`Cover` fit the
  container's content box (inside its padding), so the workshop's margin
  becomes padding on a fit container above the chrome strip. Whether the
  clamp survives (unclamped `Contain`, or a `max_scale`) is decided before
  the enum is written.
- **Composition:** the fit is outer, the app's transform inner —
  offset `fit.offset + own.offset × fit.scale`, scale `fit.scale × own.scale`
  — matching how `place()` applies an offset in the parent's frame.
- **Readers.** Every render walk already reads `render_node_transform`. Two
  sites read the raw slot and switch: `place()` (`view_tree_hit_test.rs`)
  and the scroll-container walk in `view_tree_scene.rs`.
  `presence.rs` and `shared_element.rs` read the app's own transform on
  purpose and stay.
- **Where the fit is computed:** `finish_layout_with_text` (after the
  animated pass, before overlays resolve) and the tail of the text-free
  `compute_layout`; stored per `ViewId`, never in `node_transforms`. A fit
  that changes without a rebuild invalidates caches as a node-transform
  write does.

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

*Resolved & built (2026-12-23):* `StandardResolver` already reads
`view.get_key()` during layout *after* `ViewTree::new` / `set_root` /
`patch_subtree` has run `assign_auto_keys`, so no placeholder mechanism was
needed. `ViewTree::assign_auto_keys` and `patch_subtree` now both restart
auto-key paths at every anchor key (`"__@{anchor}/{i}"`, leaving root-relative
unanchored paths `"__"`, `"__0/1"` unchanged), and `ViewTree::new_in_scope`
isolates overlay trees (`"overlay:{overlay_key}"`) so unkeyed nested views and
overlays never alias the main tree. In `lumina-ui`, all built-in overlays
(`Modal`, `Tooltip`, `Dropdown`, `Popover`, `Presented`, `PresentExt`,
`Floating`, `ToastLayerExt`, `MenuBar`, `ContextMenu`) and stateless widgets
(`Toolbar`, `Collapsible`, `Chip`, unlabelled `InteractiveSurface`) omit
build-counter keys and preserve existing trigger keys, while stateful widgets
(`Slider`, `XyPad`, `ColorPicker`, `TextInput`, `TextArea`, `NumberInput`,
`Tabs`, `SegmentedControl`, `ListView`, `VirtualList`, `Combobox`,
`MultiCombobox`, `DatePicker`, `Calendar`, `ForeignViewport`, `Canvas`,
`MenuBar`/`ContextMenu`/`Select`/`MenuButton`, `captioned`, `PageContainer`,
`Markdown`) anchor on their persistent `SignalId`, GPU resource ID, or label
via `claim_scoped_key`.

---

## Order

1. **Built.** Size transitions, with the FLIP decision above, and the
   value-override pass folded in. Tests: a spring from a percentage to a
   pixel size; a retarget mid-flight; siblings that flex reflow every
   frame; a FLIP'd child is not chased by the reflow; reduced motion is
   instant; a window resize tracks the edge; opting out lands; the progress
   fill and `split_view`'s collapse move on a spring.
2. **Built.** Content fit (`ContentFit::{Contain, Cover, ScaleDown, Scale}`,
   `Style::content_fit`, `Style::content_fit_scale_bounds`, `PointerEvent::scale`,
   `ViewTree::get_rendered_scale`, `place()` routed through
   `render_node_transform`). Verified with unit, walk-parity, GPU visual
   equivalence, and `glass_workshop` canvas tests.
3. `split_view` and the workshop (section 3), each checked with
   `check_continuity` against the acceptance above, and a golden of the
   workshop mid-collapse.
4. The image viewer (section 4), checked the same way.
5. **Built.** Generated keys (section 5): anchored auto-keys + scoped overlay
   `ViewTree` in `lumina`, structural/signal-anchored widget and overlay keys
   in `lumina-ui`.
