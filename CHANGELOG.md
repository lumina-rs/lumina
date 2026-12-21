# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Added
- **Inheritable typography on `Style`:** added `Style::{font_size, line_height, font_weight, letter_spacing, typography}` and `Style::inherited_text_metrics` (stored in `Style`'s lazily boxed cold layout block with zero inline size growth on `Style`/`View` and zero heap cost when unset), cascading down text layout measurement, scene generation, and `SceneCache` context hashing to `TextTier::Body` leaves while preserving explicit leaf overrides and non-Body tiers (`Heading`, `Caption`, etc.).
- **Expanded motion-continuity engine (`lumina::continuity`, re-exported from `lumina::tools`):** promoted `ContinuityRecorder` / `ContinuityReport` to an always-available zero-extra-dependency module (keeping `serde` derives feature-gated and backwards-compatible via `#[serde(default)]`), added `ContinuityRecorder::mark_input()`, `ContinuityReport::{stalls, never_settled, cut_exits}` (`MotionStall`, `UnsettledRegion`), and reasoned policy enforcement (`ContinuityPolicy`, `ContinuityAllowance`, `ContinuityViolation`, `ContinuityReport::check`).
- **Web accessibility caret field-identity handoff (`ImeFieldIdentity`):** added `ImeFieldIdentity` and `PlatformOutput::ime_field_identity` so the focused editable field's accessible name (including `labelled_by` caption resolution), description, placeholder, role, direction, and ARIA states flow from `ViewTree` onto `WebIme`'s active `<input>`/`<textarea>` before focus (and follow `<input>` ↔ `<textarea>` switches while clearing on disable), while `WebAccessibilityBridge` hides the focused field's shadow twin (`aria-hidden="true"`, `tabindex="-1"`) until editing ends.
- **Web `LuminaApp::last_fidelity_report()`:** wired `Compositor::take_fidelity_report()` and `warn_on_start` into `LuminaApp::render_internal` and exposed `LuminaApp::last_fidelity_report()`, bringing the standalone web bridge to parity with `Renderer` and `HeadlessContext`.

### Fixed
- **Feedback with backdrop blur:** added `Compositor::plan_feedback_backdrop` (and non-sRGB alias views on feedback buffers) so backdrop blur regions under active temporal feedback capture and blur the live feedback trails directly onto the output instead of dropping with `Dropped::FeedbackBackdrop`, keeping foreground content crisp above the glass while preserving reduced-transparency solid fallbacks.
- **`Gradient::period_px` / `phase_px` for radial and conic gradients:** removed the `GradientType::Linear` debug assertion in `Gradient::{period_px, phase_px}`, packed `[period_px, phase_px]` into `params1.zw`, and implemented radial (isotropic physical-pixel rings / focal mean-radius scaling) and conic (DPI-invariant inscribed-rim arc length) pixel-period tiling in `sdf.wgsl`.
- **DualFilter variance calibration (`DUAL_FILTER_VARIANCE_SCALE`):** updated `DUAL_FILTER_VARIANCE_SCALE` from `0.98` to `1.0` to match the exact analytical variance model (eliminating ~1–2% over-blur on sRGB/HDR surfaces and GPU-dependent 8-bit tail-rounding drift in calibration).
- **Exact gamma-space backdrop blur under linear compositing:** created sRGB scene, layer, `RegionBlurPool`, and `DualFilter` mip textures with non-sRGB `view_formats` aliasing (`format.remove_srgb_suffix()`) and routed `BlendSpace::Srgb` backdrop capture blits and blur passes (Gaussian, Kawase, DualFilter, and progressive mip pyramids) through their non-sRGB alias views and raw pipelines so hardware filtering averages encoded sRGB bytes directly without per-tap shader transfer functions.
- **Feedback preset decay retuning:** retuned `FeedbackConfig::{tunnel, trails, psychedelic, ripple}` decay defaults (`0.85`, `0.72`, `0.85`, `0.81`) to match their intended single-decay persistence after the double-decay fix.
- **`ViewTree::painted_regions` viewport clipping and overlay exit ghosts:** intersected window-space `visible` rects with the root viewport (so offscreen overlays such as a trailing drawer sliding in from `x = viewport.width` are not reported as visible before crossing the viewport edge) and emitted `overlay.tree.presence_ghosts` with `Carrier::ExitGhost` and the `overlay:<key>/` prefix (matching main-tree presence ghosts).
- **Closing overlay early-removal cutoff:** lowered `ViewTree::update_overlay_animations`'s closing removal threshold from `animation_progress < 0.01` to `< 0.001` (matching `Spring1D`'s `REST_1D`), eliminating the 3–9 px visible cut-exit pop when closing drawers, sheets, and fullscreen covers.
- **Blurred text shadow inter-glyph overlap seams:** multi-glyph blurred text shadow runs (`shadow_blur >= 0.5`) now accumulate per-glyph 32-tap shadow coverages additively into a reusable `R8Unorm` per-run coverage target (`fs_shadow_coverage`) and composite the run's shadow once with `shadow_color` (`shadow_composite.wgsl`), eliminating dark overlap compounding between neighbouring glyphs while keeping single-glyph and hard shadows on the direct/fused zero-overhead path.
- **Odd-pixel offscreen layer corner anti-aliasing parity:** raised the SDF `coverage_footprint` / `aa_iso` gradient floor from `0.5 * spans.x` to `spans.x` in `sdf.wgsl`, making isotropic transforms 2×2-block-parity independent so corners in odd-origin offscreen layers match direct rendering across `1×`, `1.5×`, and `2×` scale factors.
- **`Gradient::focal()` shader support:** wired radial gradient focal points (`params1.xy`) into `sdf.wgsl`'s `gradient_compute_radial_t` using the SVG/Canvas2D focal-circle solution with `||f|| <= 0.999` clamping, and defaulted unset `focal` to `center` so calling `.center(...)` without `.focal(...)` stays uniform.
- **Interaction-group ripple & reveal propagation:** pressing or hovering an `interaction_group()` (such as a `checkbox`, `toggle`, or `radio` label) now propagates ripples to `follow_group(InteractionState::Pressed)` descendants and reveal highlights (enter/move/leave) to `follow_group(InteractionState::Hover)` descendants.
- **Glyph atlas shelf pinning across adjacent large sizes:** `ShelfPacker` now tracks per-entry `last_used` frames and reclaims horizontal gaps occupied by dead glyphs on pinned shelves (clearing evicted sub-rects while preserving all live glyphs and bulk-`keep()` shelves), preventing drops when a frame mixes hits with new keys at `max_side` (e.g., 512 px followed by 640 px).
- **Cached scroll container `FidelityReport` replay on blit hits:** `ContentLayerEntry` now stores the per-container drops and degradations recorded when its scroll RTT was rendered (scene-walk `NestedFilter`, text `Glyph` drops/degradations, `VibrantTextFilter`, and RTT `BackdropBlur` / `BlurReach`) and merges them into the frame's `FidelityReport` on every cache-served blit frame rather than reporting them only on render frames.
- **Debug layout lints for unmeasured text and ignored root insets:** `ViewTree::compute_layout` now emits a one-time debug `tracing::warn!` (and documents in rustdoc) when a view with non-empty text lays out to `0 px` on an `auto` axis without a `TextMeasurer`, and `lint_layout` warns once when the `ViewTree` root sets insets or margins ignored by Taffy.
- **Reduced-transparency fallback shape & rotation on auto/feedback paths:** `BackdropRegion::solid_fallback_quad` now preserves `ClipShape` (`Ellipse`, `Polygon`, `Line`) and Z-axis `rotation`, matching the clipped and simple paths (`fallback_beneath`).
- **Simple/no-backdrop paths with `Quad::to_instance` glass quads:** gated `SortedRenderData`'s `Background`-layer backdrop `debug_assert!` on backdrop-enabled passes so `Quad::to_instance` quads rendered via `render_simple`, `render_to_view`, feedback, or RTT paths no longer panic in debug builds while preserving `(layer, z)` ordering.
- **Zero-radius backdrop capture resolution:** `BackdropConfig` with `blur_radius <= 0.0` (and no `BlurRamp`) now captures at full physical resolution (`effective_capture_scale = 1.0`) instead of resampling at the default `0.5` downscale factor, keeping `blur(0)` backdrops pixel-sharp.
- **Hit-testing & rendered bounds for `Style::scale_3d` / `Style::scale_uniform`:** `ViewTree` hit-testing and `get_rendered_bounds` now fold quad-only `Style::scale_3d` around `transform_origin` (before planar rotation) to match GPU vertex placement without scaling children.
- **Fractional clipped-path scissor rounding:** fixed off-by-1px right/bottom scissor truncation (`floor(x) + ceil(w)` instead of `ceil(x + w) - floor(x)`) across clipped backdrop group scissors, `MaskWindow::scissor`, and isolated-layer composite bounds.
- **Presence `ViewTransition::identity()` enter/exit no-op snapping:** `ViewTree::freeze_presence_exits` and `capture_presence_exits_from` now skip capturing frozen `Ghost`s when an exiting child's resolved exit transition is `ViewTransition::identity()`, and `PresenceState::seed` starts identity enters settled immediately (skipping the enter spring and stagger delay while keeping FLIP layout tracking intact). Eliminates full-opacity frozen exit ghosts from FLIP-only `animate_children` containers (such as `segmented_control` and `tabs`) bleeding through transparent rows in cached `Overflow::Scroll` containers, and stops identity-enter mounts from blocking `ContentLayerCache` quiescence.
- **Flat-path equal-`z` layering across layered `Frame` verbs:** `Frame::view_tree`, `Frame::animated_view_tree`, `HeadlessFrame::view_tree`, `HeadlessFrame::animated_view_tree`, `quads`, `add_render_data`, and `positioned_text` now preserve per-submission call order in `SortedRenderData` when `z` values tie, so an earlier tree's text (and text decorations) no longer leaks over a later tree's quads or RTT image at the same `z`. Text span backgrounds (`under_text`) and underlines/strikethroughs/selections/carets (`over_text`) now sort by explicit `ItemKind` at the owning text's exact `(layer, z, call_order)` instead of synthetic `±0.001` `z` offsets.

## [0.2.0] - 2026-12-19

### Added
- **Async `wasm32` swapchain screenshot readback:** added `TextureReadback::read_pixels_async`, requested `COPY_SRC | COPY_DST` on `wgpu::Backend::BrowserWebGpu` surfaces (where `wgpu`'s `Surface::get_capabilities` reports `RENDER_ATTACHMENT` only despite WebGPU supporting both flags on standard canvas formats), and wired `Renderer::request_screenshot` / `take_screenshot` on `wasm32` via `wasm_bindgen_futures::spawn_local` + redraw wake, enabling non-blocking WebGPU canvas frame capture for browser devtools and `lumina-mcp`.
- **RTL layout & logical `Style` primitives (Phase 1):**
  - Added `Direction::{Ltr, Rtl, Auto}` and `ResolvedDirection::{Ltr, Rtl}` with `Style::direction(...)`, `View::direction(...)`, top-down inheritance across `ViewTree` (including `patch_subtree` and UAX #9 first-strong-character detection for `Direction::Auto`), and `ViewTree::resolved_direction` / `ViewTree::root_direction`.
  - Added logical edge builders on `Style` (`margin_inline_*`, `margin_block_*`, `padding_inline_*`, `padding_block_*`, `inset_inline_*`, `inset_block_*`, `border_inline_*`, `border_block_*`, `corner_radii_logical`), `StyleOverride::corner_radii_logical`, and direction-aware `*_for(ResolvedDirection)` accessors while preserving `Style`'s inline size budget and zero-allocation hot path.
  - Wired `ResolvedDirection` into Taffy layout (`taffy::Direction`), quad/material border & corner lowering, style/scene cache invalidation, `ScreenTransition::trailing_sign`, and `PanEdge::{Leading, Trailing}` (including physical-edge yield resolution).
- **RTL text direction, alignment & bidi editing (Phase 2):**
  - Added per-paragraph base-direction forcing (`U+200F RLM` / `U+200E LRM` with `BufferLine` metadata tagging and zero-allocation fast paths for already-matching LTR/RTL lines), `TextRun::direction` / `align`, `TextBuilder::direction` / `align`, and `PositionedText` / `QueuedText` direction & alignment propagation with full buffer and instance cache invalidation.
  - Resolved `TextAlign::{Start, End}` against `ViewTree::resolved_direction` and delegated per-line wrapped/overflowing-ellipsized alignment to `cosmic-text` without double-offsetting single-line RTL text.
  - Fixed `TextRenderer::get_cursor_pos`, `get_selection_rects`, `hit_test`, `cursor_up`/`cursor_down`, `hit_rows_with_bounds`, and `EditTextLayout::from_buffer` for RTL/mixed-bidi runs (including right-edge RTL leading carets, empty-line alignment origins, positive-width disjoint visual selection spans, and prefix-stripped raw byte offsets).
  - Added `TextRenderer::get_cursor_pos_with_affinity`, `move_cursor_visual_left` / `move_cursor_visual_right` / `move_cursor_visual`, and `TextHitCache::{rtl, visual_step_left, visual_step_right}` for visual arrow navigation across bidi run boundaries.
- **RTL horizontal scrolling & accessibility (Phase 3):**
  - Updated `ViewTree::content_size` for Taffy reversed scroll origins (RTL left overflow), added `ViewTree::scroll_range` / `scroll_range_by_key`, and fixed `cached_container_overscan` to extend overscan toward hidden left content in RTL.
  - Added `Scroller::{with_direction, set_direction, direction, max_scroll_x, max_scroll_y, child_translation_x, child_translation, apply_reveal_delta}` and `reveal_delta_for` so RTL horizontal scrollers rest at the inline-start (right) edge with natural pan/wheel signs and positive child translations.
  - Added `AccessibilityAttrs::direction`, propagated `ViewTree::resolved_direction` into AccessKit `TextDirection` on every published node, emitted minimal inheriting `dir="rtl"` / `dir="ltr"` overrides in the web ARIA bridge, and fixed RTL horizontal scrollbar `scroll_position` reporting.

### Fixed
- **Generic CSS font families in `TextRenderer`:** `font_family("monospace")`, `"serif"`, `"sans-serif"`, `"cursive"`, and `"fantasy"` (case-insensitive) now resolve to their corresponding `cosmic_text::Family` generic variants instead of falling back to sans-serif, with platform fallback seeding and clean fallback to sans-serif when only bundled fonts are loaded. Inline spans that switch `font_family` no longer inherit the default sans-serif family's OpenType features (such as Inter's `cv05`).
- **Text decorations inside cached and direct scroll containers:** partitioned text decoration quads (span backgrounds, underlines, strikethroughs, selections, and carets) per scroll container and z-band so cached `Overflow::Scroll` containers draw their decorations inside `content_layer_rtt` (clipped to the scroll viewport with span backgrounds behind glyphs, tracked in `plan_scroll_rtt_damage`) and direct-scroll containers clip decorations to the container's visible viewport.
- **Cross-platform live-region announcements (macOS, Linux, Windows, Web):** added a shared `LiveAnnouncementTracker` diffing published `Live::Polite` and `Live::Assertive` views across delivered frames. On desktop, `AccessibilityBridge` routes announcements through synthesized `Role::Label` leaf nodes (fixing macOS silently dropping `Alert`/`Status` live announcements because `accesskit_macos` reads `node.value()`, while avoiding `UIA_ValuePatternId` exposure on Windows and duplicate child announcements on Linux/Windows). On web, `WebAccessibilityBridge` mounts persistent alternating `aria-live="polite"` / `aria-live="assertive"` (`aria-atomic="true"`) regions in `document.body` outside `role="application"` so freshly inserted toasts, alerts, and validation errors announce reliably across browsers and repeated identical messages still mutate the DOM.

## [0.1.3] - 2026-12-18

### Fixed
- Transformed view trees drawn as offscreen images (`RenderTransform` scale/opacity) now render their screen transitions, shared-element morphs, overlays, and overlay cursors instead of returning early and reporting `Dropped::TransformedTreeOverlays`.
- Text-only overlays on the clipped path now route by explicit overlay phase index instead of magic z-band thresholds, creating their overlay phase with no quad groups (eliminating `Dropped::OverlayText`) and keeping high-z (`>= 1000`) main-tree text in the main phase.
- `ContentLayerCache` now tracks live texture generation handles for managed textures (and flags dynamic textures), invalidating cached scroll RTTs and strip reuse immediately on in-place `TextureManager::update`, `update_region`, `resize`, or `remove` without requiring a `ViewTree` rebuild.
- Zero-opacity backdrop regions now short-circuit before blur/composite passes in `backdrop_subpass`, and premultiply-fallback glass fades (under stencil clips and with inner clips) are verified end to end.

## [0.1.2] - 2026-12-18

### Fixed
- `View::on_key_down`, `View::on_key_up`, `View::on_focus`, and `View::on_blur` now chain with any existing handler on the view instead of silently overwriting it. Chaining a key or focus/blur handler onto a built widget (such as `text_input(...).build().on_key_down(...)`) no longer clobbers the widget's built-in typing or focus bookkeeping: newly attached key handlers run first and fall through to the existing handler on `EventResult::Propagate`, and focus/blur handlers run in registration order.

## [0.1.1] - 2026-12-18

### Added
- **Full reactive feature ladder** (zero `unsafe`, zero `Any`/downcasting):
  - `untrack`, `Signal::mutate`, `Signal::update_unchecked`, `Computed::with`, `Computed::with_untracked`, and `Computed::version`.
  - `LinkedSignal` / `linked_signal` (`new` and `from_source`) for derived state that supports local overrides and resets cleanly when its source changes.
  - Scoped reactive ownership via `Owner`, `create_root`, `on_cleanup`, and `Effect::dispose`.
  - Fine-grained reactive stores (`Store<T>`, `StoreField`, `OptionField`) and companion `lumina-engine-macros` crate (`#[derive(Store)]`, behind default feature `macros`).
  - Async data primitives (`Resource<T, E>`, `ResourceState`) with `drain_async_tasks`, `set_task_spawner`, `set_task_waker`, and `AppLoop` integration (native + `wasm32` `Resource::new_local`).
- `Scroller::shift_vertical_offset` and `Scroller::scroll_target` for scroll-anchor compensation without interrupting momentum, gesture samples, or in-flight animated scrolls.

### Fixed
- Guarded `Effect` and `Computed` evaluation against caught panics so unwinding never leaves nodes wedged in `Computing`.
- Pruned dead `Store` field triggers before notifying subscribers, and cancelled abandoned native `Resource` task appliers on `Owner` cleanup.
- Cross-linked `Signal::set_unchecked`, `mutate`, and `update_unchecked` from `Signal::set` rustdoc for non-`PartialEq` state.

## [0.1.0] - 2026-12-17

### Added
- GPU-only `wgpu` UI compositor and `Renderer` / `AppLoop` runtime (`#![forbid(unsafe_code)]`, panic-free library lints, pure-Rust core).
- Instanced SDF shape rendering (rounded rects, ellipses, lines, polygons, arcs), per-edge rounded SDF borders, CSS-grade linear/radial/conic gradients, shadows, backdrop blur, measured glass materials, filters, and perspective transforms.
- Optional HDR pipeline (`hdr` feature: `Rgba16Float` intermediate, tone mapping, threshold bloom, scRGB and HDR10 PQ surfaces).
- Text shaping and layout via `cosmic-text` and `taffy` (Flexbox + CSS Grid), cross-OS calibrated raster text (CoreGraphics, DirectWrite, FreeType, and WebGPU browsers), optional MSDF scalable text (`text-sdf` via `fontdf`), color emoji (`color-fonts`), styled spans, and bundled Inter fonts (`default-fonts`).
- Fine-grained reactive graph (`Signal`, `Effect`, `Computed`, `batch`), closed-form exact springs, presence/layout animations, shared-element transitions, and interactive gestures.
- Incremental damage tracking, `SceneCache` replay, lazy pipeline initialization, and headless `AppLoop` PNG/video capture (`--snap`).
- Cross-platform desktop, Web/WASM (WebGPU + ARIA + multiline WebIME), Android (`android-text-input` + `lumina-android-insets`), and Linux DRM/KMS + `evdev` support.
- Accessibility via AccessKit on desktop and ARIA live mirror on web.
- Zero-stored-golden visual test harness (`testing` feature) and live inspector/continuity protocol (`devtools` feature).
