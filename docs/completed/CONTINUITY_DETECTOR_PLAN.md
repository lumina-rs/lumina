# Continuity Detector Plan

> **Status:** BUILT (2026-09-26), in lumina and lumina-devtools, and checked
> end to end against the glass workshop and the image viewer (below). The
> `check_continuity` MCP tool is live once `lumina-mcp` is rebuilt.
>
> **Problem:** the design guide's continuity test ("A change moves as one
> thing") asks an author to list every region a state change moves and make
> each one travel. Nothing checks that it was done. A region that snaps beside
> one that glides is caught today only by someone with a trained eye watching
> the app, and the list an author writes covers the view that was clicked,
> not the neighbour that snaps.
>
> **Solution:** sample where every view is actually painted, frame by frame,
> while an interaction plays out, and report each region whose painted
> geometry or opacity changes discontinuously. The sampler and the analysis
> live in lumina, which is the only place that knows every way a view can be
> painted somewhere its layout does not say. lumina-devtools records the
> samples and the MCP server exposes one tool that runs an action and returns
> the report.
>
> **Repos:** lumina (sampler, analysis), lumina-devtools (recorder, protocol,
> MCP tool), lumina-ui (no change beyond the runner already calling
> `DevToolsServer::tick` every frame).

---

## What counts as a snap

The guideline defines the failure in the user's terms: something jumps while
something else moves. The detector defines it in the engine's terms.

A **region** is a view identified by its key (its own `.key()`, or the path
auto-key `ViewTree::assign_auto_keys` gives every view). Its **visual state**
on a presented frame is its painted rectangle, clipped by its ancestors'
clips, and its effective opacity. A region is **discontinuous** on a frame
when its visual state changes by more than a floor, and that change is out of
proportion to the frames either side of it:

```
v[i]  = |state[i] − state[i−1]| / dt[i]          per edge, and for opacity
snap  ⇔ Δ[i] > floor  ∧  v[i] > K · max(v[i−1], v[i+1], v_min)
```

- **Floors:** 2 logical px on any edge; 0.25 opacity. Under the floor a
  change is a rounding shimmer, not a jump.
- **`K = 4`.** A critically damped spring's per-frame speed changes by well
  under 4× between neighbouring frames, even on its first frame from rest:
  at the default 0.3 s response, a 400 px move goes 19 px, then 42 px, then
  51 px. A snap goes 0 px, 400 px, 0 px.
- **Speeds, not deltas,** so a dropped frame (a long `dt`) does not read as a
  jump.
- **Appearing and disappearing** are opacity discontinuities. A key that
  arrives painted at opacity 1 went from 0 to 1 in one frame. A key that
  leaves the tree while painted went from its opacity to 0. The exceptions are
  views whose arrival or departure something carries (below).

Each discontinuity is then classified by what happened around it during the
same recording:

- **Snap beside motion:** some other region moved continuously during the
  recording. This is the guideline's failure, and the report leads with it.
- **Instant change:** nothing moved continuously. The whole change was
  instant, which the guideline allows when it is decided. The report lists
  these separately so an author can confirm that they decided it.

## Sampling what is painted, not what is laid out

Layout bounds are the wrong signal. A FLIP move keeps its new layout box from
the first frame and paints the old position through a transform, so a
detector reading layout would flag every correctly animated view.
`get_rendered_bounds` (`view_tree_hit_test.rs`) already folds in most of the
difference: ancestor `subtree_scale`, per-node `NodeTransform` offset and
scale, scaled scroll offsets, `Style::translation`, and planar rotation (as
an AABB). The sampler extends that composition with what it lacks:

| Painted state | Source | Why it matters |
|---|---|---|
| Opacity | `ViewTree::render_node_transform` opacity × `Style::subtree_opacity`, cascading | Presence enters and exits fade. The render transform, not the app's slot, because a morph hides its live destination by composing opacity 0 over it (`morph_hidden`) |
| Clip | Ancestor `Overflow::Hidden`/`Scroll` rects, intersected | A panel revealed by a clip that grows is a change of painted geometry |
| Shared-element flights | `SharedElementTransition` morphs: `from_key`/`to_key` → `sample(progress).rect` and opacity | While a morph flies, both endpoints are painted as the morph; the suppressed destination is not "invisible" |
| Exit ghosts | Presence `Ghost`s (`pub(crate)`), keyed, with their animated transform | A view leaving through `transition_out` is still painted after its key leaves the tree |
| Screen transitions | Both screens' `LayerTransform`s | A pushed screen's views slide with their layer, not from their layout |
| Overlays | `overlay_poses`, the pose the renderer composites each overlay with, after the overlay tree's own render transform; keys prefixed `overlay:<layer key>/` | A menu or popover that pops in is a region like any other, and each overlay is its own tree whose auto-keys repeat the main tree's |

**One composition, not two.** `node_at`, `get_rendered_bounds` and the
walker must agree on where a view is painted, or the detector reports the
difference between them. All three place a view through one step,
`place()` in `view_tree_hit_test.rs`: layout location, `NodeTransform`
offset and scale, and translation for the view; `subtree_scale` and scroll
offset for the frame its children are placed in. The walker is one `O(n)`
pass over the tree. For the same reason the screen and overlay poses come
from the functions the renderer composites with:
`ScreenTransition::layer_transform` (both screen collectors read it) and
`overlay_poses` (moved into `layout/overlay.rs` from the renderer).

Each region also records its **local placement**: its box in its parent's
content frame, the content offset and content scale it places its own
children with, and its own opacity factor. None of these change when only
an ancestor moves, zooms, scrolls or fades, so the analysis judges jumps on
them. A zoom or a scroll jump belongs to the view that zooms or scrolls, not
to each descendant it carries.

```rust
/// One view as painted on the current frame.
pub struct PaintedRegion {
    pub key: Cow<'static, str>,
    pub parent_key: Option<Cow<'static, str>>,
    /// The region this one takes over from: a morph continues the view it
    /// flies out of when the two keys differ.
    pub continues: Option<Cow<'static, str>>,
    /// Own key when set with `.key()`, else role and label (or auto-key) in
    /// the nearest explicitly keyed ancestor.
    pub name: String,
    pub rect: Rect,              // window space, unclipped
    pub visible: Option<Rect>,   // rect ∩ ancestor clips
    pub opacity: f32,            // effective
    pub local: Local,            // placement relative to what carries it
    pub carrier: Option<Carrier>,
}

pub struct Local {
    pub rect: Rect,
    pub content_offset: [f32; 2],
    pub content_scale: f32,
    pub opacity: f32,
}

pub enum Carrier { SharedMorph, ExitGhost, Screen }

impl ViewTree {
    pub fn painted_regions(&self) -> Vec<PaintedRegion>;
}
```

## Identity

A region is followed from frame to frame by its **identity**, not its
engine key. An auto-key is a path from the root, so removing one wrapper
(the workshop's split view) renames every view under it, and the old paths
go on to name different views: a first live run reported 327 lines, most of
them checkerboard cells "resizing" from lenses. The identity of a view with
a `.key()` is that key, which the author declared and which holds under any
parent. Any other view's identity is its child-index path from the nearest
declared key (`workshop-canvas/0/1`), which survives every change outside
that key's subtree.

A path identity names a view only under its parent, so it continues its
track only while its parent's track continues, and only while its role is
the same (a container re-wrapped in place, same box, different role, is
still the same region on screen). Carriers name the view they carry by
engine key, and a morph by the key it flew out of; the analysis joins both
to that view's track through the engine key. The same run after these rules
reported seven lines, each a real region.

## Reporting the outermost change

A panel that moves carries its descendants, and a subtree that arrives
arrives whole. Reporting each descendant would bury the one line that
matters. The analysis therefore:

1. **Suppresses descendants of an appearing or disappearing region.** If a
   subtree arrives, only its root is reported.
2. **Judges every region on its local placement.** A child that jumps
   because its parent jumped keeps its local placement and is carried; a
   child whose position inside its parent also jumps is a separate finding.
   A zoom or scroll jump is reported once, on the view whose content scale
   or offset jumped.

The glass workshop's minify, recorded live:

```
24 frames
instant (7):
  Slider "Split view divider" (__split_divider_SignalId(144))  disappeared  [636,0 4×720] → —  frame 2
  View __0  disappeared  [0,0 636×720] → —  frame 2
  View __1  appeared  — → [981,8 111×30]  frame 2
  View __2  disappeared  [640,0 460×720] → —  frame 2
  tooltip-2  moved  [1062,16 22×22] → [1066,12 22×22]  frame 2
  workshop-canvas  resized  [0,0 636×720] → [0,0 1100×720]  frame 2
  View workshop-canvas/0  moved, rescaled  [24,112 400×300] → [139,24 400×300]  frame 3
```

Nothing in the minify animates, so every line is instant. The canvas
resizes on frame 2 and the glass inside it re-fits on frame 3: the fit is
fed back from `after_layout`, a frame late, measured rather than inferred.
`tooltip-2` is two buttons, the inspector's minify and the pill's expand,
that share a generated key; the tool reports them as one view jumping 4 px.

Once the panel morphs into the pill, the pane and pill lines go, the flight
is continuous motion, and the canvas lines move under **snap beside
motion**. Once pane sizes animate and the fit resolves in layout, they go
too.

## Where each part lives

### lumina

- **`src/layout/painted.rs`** — the walker and `ViewTree::painted_regions`.
  It is compiled under the `devtools` feature, because nothing else needs it,
  except for the shared per-node transform step, which the hit test uses
  unconditionally.
- **`src/tools/continuity.rs`** — the analysis, as pure data in and out:

  ```rust
  pub struct ContinuityRecorder { /* frames: Vec<(dt, Vec<PaintedRegion>)> */ }
  impl ContinuityRecorder {
      pub fn push(&mut self, dt: f32, regions: Vec<PaintedRegion>);
      pub fn finish(self) -> ContinuityReport;
  }
  pub struct ContinuityReport {
      pub beside_motion: Vec<Discontinuity>,
      pub instant: Vec<Discontinuity>,
      pub frames: usize,
  }
  ```

  Pure, so it is unit-tested on synthetic sequences with no renderer, and so
  a headless test can drive it with frames it steps itself.

### lumina-devtools

- **Recorder in `tick`:** while recording, `tick` pushes
  `view_tree.painted_regions()` with the frame's `dt`. Recording is off by
  default and costs nothing when off. A cap of 600 frames (10 s at 60 Hz)
  bounds memory. A recording that hits the cap reports that it was
  truncated.
- **Protocol:** `InspectorCommand::StartContinuityRecording`,
  `StopContinuityRecording` → `ProtocolMessage::ContinuityReport`.
- **MCP tool `check_continuity`:** takes one batch action (`click`,
  `press_key`, `type_text`, `scroll`, …). It starts recording, performs the
  action, waits for idle with the same test `wait_for_idle` uses, stops, and
  returns the report as text. It is also available as a `batch` step, so a
  scripted walkthrough can check each interaction. The report is text, so
  running it after every action costs nothing like a screenshot.

## Tests

**Analysis (lumina, synthetic sequences):**
- A spring move at the default profile and at a stiff one reports nothing.
- A 0 → 400 → 0 px jump reports one move.
- A dropped frame mid-spring (`dt` = 3 frames) reports nothing.
- An appear at opacity 1 is reported. The same appear under a `SharedMorph`
  carrier, and an exit carried by an `ExitGhost`, are not.
- A child carried by its jumping parent is not reported. A child that also
  jumps inside its parent is.
- One jump among continuously moving regions is classed as beside motion. A
  jump with nothing else moving is classed as instant.

**Sampler (lumina, headless tree):**
- A FLIP'd child's painted rect is continuous across the rebuild that moved
  its layout box.
- During a shared morph, the suppressed destination is sampled as the morph
  rect, not as opacity 0.
- `painted_regions` and `get_rendered_bounds` agree for every view of a tree
  with scale, scroll, translation, rotation and a `NodeTransform`.

**End to end (lumina-devtools `tests/live_app.rs` with
`LUMINA_LIVE_CONTINUITY`, against running lumina-ui examples):**
- **The glass workshop's minify** reports the regions above.
- **The image viewer's library → detail open** was expected to report
  nothing, on the assumption that the hero flight was the whole change. It
  reports four snaps beside the flight, and they are real: the library and
  the detail pane share one key in the row (`viewer-pane`), so the swap
  between them is instant, and the grid vanishes on the frame the flight
  starts while the photograph is still at its tile. The toolbar's per-state
  bars swap on the same frame. The tool read the code's decision correctly;
  whether the decision stands is a design question it now makes visible.

## Scope

- **Geometry and opacity only.** Colour, text content and image changes are
  not continuity in the guideline's sense.
- **Direct manipulation is out of the tool's reach, as the guideline wants.**
  `check_continuity` wraps one discrete action. A drag tracks the pointer and
  is not what it measures.
- **Automated regression in `cargo test`.** The analysis is pure, so an
  existing hand-stepped test such as `lumina-ui/tests/image_viewer_hero.rs`
  can assert an empty report. Running it for any example without
  hand-writing the runner's frame order needs a headless app runner that
  steps real frames. That is a separate capability, and this plan names it
  without building it.
