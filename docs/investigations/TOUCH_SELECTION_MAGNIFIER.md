# Touch selection magnifier (loupe) — investigation

**Question:** what does it take for a Lumina app (first target: WASM in Chrome on
Android) to show the magnifier that operating systems draw while a finger places a
caret or drags a selection handle, in both the Apple and the Google idiom?

**Answer in one line:** the selection *model* and the touch *event path* already
work; what is missing is (1) one engine render primitive — a backdrop region that
samples the scene at an offset and a uniform zoom — and (2) the whole touch
text-selection chrome in lumina-ui (long press, handles, magnifier overlay, edit
menu), which `docs/implementation_plans/ANDROID_SUPPORT_PLAN.md:228` already names
as a known gap. **No platform draws this for us, on any target.** The magnifier,
handles and edit menu are text-widget chrome (`EditText` on Android, `UITextView` on
iOS, `<input>`/contenteditable in a browser), not an OS overlay; a GPU surface driven
by winit gets none of it, exactly as it gets no caret or selection highlight. On the
web the hidden `<input>` is `opacity:0; pointer-events:none` and every touch is
default-prevented, so Chrome never starts its own selection gesture either. The
feature therefore gates on `PointerType::Touch`, never on `target_arch`.

## 1. What the two platforms do

Numbers marked ≈ are from memory of the platform sources and need a check against
a device before they become theme defaults.

| | Apple (iOS 15+) | Google (Android 9+, `android.widget.Magnifier`) |
|---|---|---|
| Shape | Round (caret placement) / pill (handle drag); thin border, soft shadow | Rounded rectangle, ≈100×48 dp, ≈2 dp radius, ≈4 dp elevation |
| Zoom | ≈1.5–2× ; content is *re-rendered* at scale, so glyphs stay crisp | ≈1.25× ; samples the surface pixels, so glyphs are upscaled; Android 10+ text uses a fisheye variant |
| Position | Centred above the finger, follows x and y; stays inside the window | ≈42 dp above the source point, follows x; clamped to the window |
| Appears on | Touch-and-hold then drag in editable text (caret placement); dragging either selection handle | Dragging the insertion handle; dragging either selection handle; long-press caret drag |
| Disappears | On release, short fade | On release |
| Shows | The caret or selection *inside* the loupe | Same (Android draws the magnified pixels without the handles) |
| Handles | Lollipops: circle knob on a thin vertical bar, start at top-left, end at bottom-right, accent tinted | Teardrops hanging below the line; insertion handle centred, selection handles mirrored |
| Long press in editable text | Caret placement with loupe (no selection) | Selects the word, shows handles + floating toolbar |
| Long press in static text | Selects the word, shows handles + edit menu | Same |
| Double tap | Selects the word | Selects the word |

The difference that matters for the engine: Google magnifies pixels, Apple re-renders.
A pixel-sampling primitive reproduces Google exactly and Apple approximately (at 2×
on a DPR-3 phone the softness is tolerable; on DPR 1–2 it is visible).

## 2. What exists today

### Selection model — complete enough

- `TextField` (`src/text/field.rs:122`) with `selection()`, `set_selection()`,
  `selected_text()`; `TextSelection { anchor, active }` (`src/text/renderer.rs:363`).
- `TextEditInteraction` (`src/api/text_edit.rs:36`): `pointer_down/move/up`,
  `double_click` → word, `triple_click` → line. No "extend by word while dragging",
  no notion of *which end* is being dragged.
- Word boundaries exist twice with different semantics: `src/text/selection.rs:89`
  (Unicode `split_word_bounds`) and `src/api/text_edit.rs:146` (alnum runs). Pick one
  before long-press-to-word.
- Geometry: `TextRenderer::get_cursor_pos(buffer, index) -> (x, y, h)`
  (`src/text/renderer.rs:2001`) and `get_selection_rects(buffer, start, end)`
  (`:2366`) give handle anchor points. Per frame the compositor publishes
  `TextHitCache { text_origin, rows: Vec<Vec<(x, byte)>>, line_height }`, one row per
  visual row (`src/compositor/state.rs`), with both directions: `hit_test` (point →
  byte) and `caret_position` (byte → row and x).
- Only the **caret** rect reaches window coordinates
  (`Compositor::ime_caret_rect`, `compositor.rs:1557` → `PlatformOutput::ime_cursor_rect`).
  Selection endpoint rects are computed in `generate_edit_decoration_quads`
  (`src/compositor/render/text_helpers.rs:576`) and discarded.
- `TextField::set_selection` cancels IME composition and breaks the undo group
  (`field.rs:326`). A handle drag calls it every pointer move.

### Touch path — already reaches text fields

- winit on web turns `pointerType == "touch"` into `WindowEvent::Touch`;
  `ViewTree::handle_touch` (`src/layout/view_tree_winit.rs:650`) synthesises
  `PointerEvent`s with `PointerType::Touch`, 8 px slop, scroll arbitration.
  Drag-to-select by finger therefore works with no changes, provided the field
  captures the pointer before slop is exceeded (it does: `ConsumeAndCapture`).
- `pointer_type` is read in exactly two places in the engine (pan threshold) and
  nowhere in lumina-ui. `click_count` works for touch, so double-tap-to-word is
  reachable today; nothing calls it.
- **No long press** on the winit/web path. `TouchGesture::LongPress` exists only in
  the evdev recognizer (`src/platform/input/touch.rs:52`) and
  `view_tree_evdev.rs:105` discards it. `View` has no `on_long_press`.
- Web: `touch-action:none` + `preventDefault` on the a11y container
  (`src/a11y/web.rs:919`, `:823`); `WebInputMode::Mobile` routes text through the
  hidden input's `beforeinput` and keeps its `setSelectionRange` in sync
  (`src/web/ime/mod.rs:403`). No browser chrome can appear, none must be suppressed.

### lumina-ui — no touch chrome at all

- `text_input.rs` / `text_area.rs` / `number_input.rs`: press → hit test → cursor,
  move with button 1 → extend, up → release. No touch branch, no double tap, no
  handles, no context menu on touch; clipboard is keyboard chords, compiled out on
  wasm. `rich_label` `.selectable()` only flips `pointer_events`; static text is not
  selectable.
- `TextFieldState` exposes `cursor()` and `has_selection()` but not `selection()`.
- Overlay vehicle exists: `OverlayRegistration::Floating`
  (`lumina-ui/src/overlay/registration.rs:308`, "selection marquees, drag previews")
  → `OverlayLayer` with `.z_index()`, `.hit_test_content(true)`, non-blocking. It
  has no builder; `resolve_context_menu` (`resolver.rs:642`) shows the point-anchored
  positioning with edge flipping that a loupe reuses.
- Theme: per-widget defaulted accessors on `Theme` (`theme/mod.rs:4057`);
  platform identity is behavioural (`interaction_feedback()`, `density()`,
  `separator_style()`…), not an enum. A loupe adds `selection_magnifier()` the same
  way. `PopoverSurface::Bare` exists for content that paints its own chrome.

### Render primitives — the load-bearing gap

Two candidate mechanisms were examined.

**(a) Backdrop sampling — the right base, one primitive short.**
Any quad whose material needs a composite pass gets a `BackdropRegion`
(`src/compositor/render/mod.rs:620`) whose capture box is `region.aabb()` plus blur
padding (`src/compositor/render/backdrop_subpass.rs:495`). The copy is region-sized
into a pooled slot, blurred, then composited by `material.wgsl` through
`composite_uv_rect` — a real UV offset+scale, but derived, never author-set.
An overlay-band region samples the accumulating `clipped_scene_target`, i.e. the
whole UI beneath it including text (proven by
`tests/visual/clipped_backdrop_overlay.rs`). `Shape::Ellipse`, corner smoothing,
border and shadow all come free from the owning SDF quad.

What is missing:
1. **A sample offset.** `BackdropConfig` (`src/compositor/config.rs:285`) has no
   `sample_offset`; a region can only show what is directly beneath it. A loupe above
   the finger must say "sample from N px below me".
2. **A uniform zoom.** `DisplacementShape::ConvexLens` (`material.wgsl:437`) is a
   parabolic fisheye, 2× at the exact centre falling to 1× at the rim. Google's
   magnifier and Apple's loupe are flat.
3. `blur_radius = 0` still runs one Kawase iteration over a full-size slot
   (`blur_plan.rs:163`); a magnifier wants to skip to the copy/composite.
4. `ExpandedRect::new_with_extra_padding` (`region_blur_pool.rs:941`) was written
   for displacement that reads outside the box and is never called with non-zero
   padding; the offset capture needs it.
5. `capture_scale` clamps at 1.0, so no supersampling for crisper zoom.

**(b) Re-render at scale — crisp, more machinery.**
`SharedElementSnapshot` / `FrozenFragment` (`src/layout/shared_element.rs`) freezes
a scene fragment (quads + text, not pixels) and rect-maps it through
`LayerTransform { scale, anchor, offset }` (`src/layout/layer_transform.rs:34`).
That is Apple's approach and yields sharp glyphs, but it only shows the frozen text
view, not the arbitrary scene, and every capture path is internal and keyed to its
feature. `insert_texture_quad` (`state.rs:619`) has no source rect; there is no way
to turn a render target into a `TextureId` for `View::image`. Screenshot readback is
CPU-blocking. Nothing here is per-frame usable without new public API.

## 3. Recommendation

Build the Google-faithful, Apple-approximate loupe on (a). Name the missing
primitive rather than working around it (repo rule: missing primitives over
workarounds).

### Phase 1 — engine primitive: offset + zoom backdrop

- `BackdropConfig::sample_offset: [f32; 2]` (logical px, scene-space displacement of
  the capture box) and `sample_scale: f32` (≥ 1.0, uniform).
- Thread the offset into the `ExpandedRect` at `backdrop_subpass.rs:495` via
  `new_with_extra_padding`; the composite UV then maps the loupe's local [0,1] onto
  the *offset* capture, scaled about its centre.
- `DisplacementShape::Magnify { scale }` or a dedicated branch in
  `apply_displacement_sdf`: `result_uv = center + (uv - center) / scale`.
- Skip the blur plan entirely when `blur_radius == 0` and no ramp.
- WebGPU: same path, no cfg; keep `textureSampleLevel` discipline; run
  `cargo test --test wgsl_web_validation -- --ignored`.
- Golden test: text under an ellipse loupe in overlay band 0 with offset
  `(0, 60)` and scale 1.25 and 2.0.

Public surface: `Material::magnifier(scale, offset)` next to `backdrop_blur`, so a
`View` with `Shape::Ellipse`, border and shadow *is* the loupe.

### Phase 2 — engine plumbing the chrome needs (small, independent)

- Publish selection endpoint rects in window coordinates next to `ime_caret_rect`
  (`text_helpers.rs:647` already has them): `selection_rects(key) -> Vec<Rect>` or a
  `(start_rect, end_rect)` pair on `PlatformOutput`.
- `TextField::adjust_selection(anchor, active)` that does **not** cancel composition
  or break the undo group, for per-move handle drags.
- Long press on the winit/web touch path: record the start instant in
  `TouchSequence` and fire once when `TouchMode::Tap` outlives ≈500 ms within slop;
  expose as `View::on_long_press`. Reuse the evdev `TouchGesture::LongPress` shape
  so the DRM path can join later.
- Reconcile the two word-boundary functions (keep the Unicode one).

### Phase 3 — lumina-ui touch text selection (the bulk of the work)

- `TextFieldState::selection()` accessor; inverse hit-cache helper
  (byte → caret x/y) beside `text_hit_test` in `lib.rs:337`.
- Touch branch in the three text widgets: long press → Apple: caret placement with
  loupe; Google: word select with handles. Double tap → word (via `click_count`).
- Selection handles as a `Floating` overlay (add a builder), `hit_test_content(true)`,
  positive `z_index`; drag updates the field through `adjust_selection`, with
  word-granularity extension after a long-press start. Handles are held to
  `Density::min_target_size` by `tests/target_size.rs`.
- Magnifier overlay: one `View` with `Material::magnifier`, `Shape::Ellipse` or
  rounded rect, positioned by the context-menu anchoring code with flip/clamp;
  visible only while a caret or handle drag is live; caret and selection remain
  visible inside because they are part of the sampled scene.
- Theme: `Theme::selection_magnifier() -> MagnifierTheme { style: Round | Bar, zoom,
  size, offset, radius, border, shadow, appear/disappear timing }` and
  `selection_handles() -> HandleTheme { style: Lollipop | Teardrop, color }`,
  defaulted; `frosted`/`obsidian`/`aqua` pick Apple values, `ember`/`solstice`/
  `glass` pick Google values, `breeze` Google-shaped handles with a round loupe is
  acceptable pending taste.
- Edit menu (cut/copy/paste/select all) as a `Popover` above the selection; wasm
  clipboard goes through the existing web text-input driver.
- Testing on the phone: extend `examples/form_demo_web`, copy
  `touch-action: none` on the canvas from `navigation_demo_web/index.html` first,
  `trunk serve --release --address 0.0.0.0`, Chrome on Android with WebGPU.
  Consider `text-sdf` for the field under test; it does not fix upscale softness in
  the pixel-sampling loupe but keeps the base text clean.

### Follow-up if softness is unacceptable for the Apple idiom

A crisp loupe re-renders the text subtree at scale: a public "freeze this view's
fragment and draw it through a `LayerTransform` into a clipped shape" built on the
shared-element `FrozenFragment`. Defer until Phase 1 has been judged on a device.

## 4. Effort

| Piece | Size | Blocks |
|---|---|---|
| Phase 1 offset+zoom backdrop | 2 config fields, padding wiring, one WGSL branch, blur skip, 2 goldens | everything visual |
| Phase 2 endpoint rects, `adjust_selection`, long press, boundary merge | four small engine changes, each testable alone | Phase 3 |
| Phase 3 chrome | new widget-level subsystem: handles, loupe, menu, theme tokens across 9 themes, 3 widgets, wasm demo | ships the feature |
