# Continuity Detector Plan

> **Status:** PROPOSED (2026-09-26).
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
| Opacity | `NodeTransform::opacity` × `Style::subtree_opacity`, cascading | Presence enters and exits fade; shared-element suppression hides live endpoints at opacity 0 |
| Clip | Ancestor `Overflow::Hidden`/`Scroll` rects, intersected | A panel revealed by a clip that grows is a change of painted geometry |
| Shared-element flights | `SharedElementTransition` morphs: `from_key`/`to_key` → `sample(progress).rect` and opacity | While a morph flies, both endpoints are painted as the morph; the suppressed destination is not "invisible" |
| Exit ghosts | Presence `Ghost`s (`pub(crate)`), keyed, with their animated transform | A view leaving through `transition_out` is still painted after its key leaves the tree |
| Screen transitions | Both screens' `LayerTransform`s | A pushed screen's views slide with their layer, not from their layout |
| Overlays | `ViewTree::overlays()` roots with their entry transform | A menu or popover that pops in is a region like any other |

**One composition, not two.** `node_at`, `get_rendered_bounds` and the
sampler must agree on where a view is painted, or the detector will report
the difference between them. Today `get_rendered_bounds_recursive` mirrors
`node_at_recursive` by hand. The sampler is built on a single walker that
yields each view's painted transform, clip and opacity. `get_rendered_bounds`
becomes a lookup over that walker, and the hit test reuses its per-node
transform step. The walker is one `O(n)` pass, where the current lookup is
`O(n)` per view.

```rust
/// Where one view is painted on this frame.
pub struct PaintedRegion {
    pub key: Cow<'static, str>,
    /// Nearest ancestor-or-self key set with `.key()`, for a readable report.
    pub anchor_key: Option<Cow<'static, str>>,
    pub type_name: &'static str,
    pub label: Option<String>,
    /// Painted rect, before clipping.
    pub rect: Rect,
    /// `rect` ∩ ancestor clips; empty when clipped out.
    pub visible: Rect,
    pub opacity: f32,
    /// What paints this view right now, when something other than the view
    /// itself does it.
    pub carrier: Option<Carrier>,
}

pub enum Carrier { SharedMorph, ExitGhost, Screen, Overlay }

impl ViewTree {
    /// Every view's painted state on the frame just rendered.
    pub fn painted_regions(&self) -> Vec<PaintedRegion>;
}
```

## Reporting the outermost change

A structural swap renames every automatic key under it, and a panel that
moves carries its descendants. Reporting each of them would bury the one
line that matters. The analysis therefore:

1. **Suppresses descendants of an appearing or disappearing region.** If a
   subtree arrives, only its root is reported.
2. **Reports a moving view only when its move relative to its parent is also
   discontinuous.** It compares each region's rect in its parent's painted
   frame. A child that jumps because its parent jumped is carried; a child
   whose position inside its parent also jumps is a separate finding.

In the glass workshop's minify this produces the lines the guideline's
worked example names, and nothing under them:

```
snap beside motion (3):
  workshop-canvas            resized   [0,0 848×720] → [0,0 1200×720]   frame 1
    └ scene wrapper (auto)   moved     x 124 → 300, scale 0.62 → 0.88   frame 2
  inspector pane (auto)      disappeared                                frame 1
instant (1):
  minified pill (auto)       appeared  [1012,16 172×40]                 frame 1
```

(This is the expected output before the fix. Once the panel morphs into the
pill, the pane and pill lines go and the carrier is `SharedMorph`. Once pane
sizes animate, the canvas lines go.)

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

**End to end (MCP, against lumina-ui examples):**
- **Known good:** the image viewer's library → detail hero reports nothing
  beside motion. If it does, the detector is wrong, not the viewer.
- **Known bad:** the glass workshop's minify reports the canvas and the pane,
  as above. `split_view`'s double-click collapse reports the second pane
  resizing.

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
