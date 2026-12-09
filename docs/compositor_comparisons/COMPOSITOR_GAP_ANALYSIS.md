# Compositor Gap Analysis Report

Based on comparative analysis against macOS Core Animation, Windows.UI.Composition, iOS UIKit/SwiftUI, and the Rust UI ecosystem, this document identifies feature gaps in Lumina and provides prioritized implementation recommendations.

> **Last Updated**: March 2026
> **Status**: All P0 and most P1 gaps resolved. Shape primitives, cursor styles, keyframe animations, animation events, advanced gradients, system preferences all complete. See "Recently Completed" section.

## Recently Completed Features

### Phase 14: Visual Vibrancy (Complete)

| Feature | Status | Notes |
|---------|--------|-------|
| Backdrop blur (Gaussian/Kawase/DualFilter) | Complete | Three algorithms for quality/performance tradeoff |
| Translucent material presets | Complete | frosted_glass, vibrant_dark, ultra_thin, thick |
| Quality presets | Complete | Performance, Balanced, Quality, Ultra |
| Vibrancy (selective saturation boost) | Complete | Boosts muted colors more than saturated |
| Noise dithering | Complete | Anti-banding for smooth gradients (blue noise) |
| Linear color space blending | Complete | Prevents dark halos around bright objects |
| Reduced transparency (a11y) | Complete | `BackdropConfig::reduced_transparency` |
| Per-region blur | Complete | Up to 16 simultaneous regions |
| Rounded blur regions | Complete | SDF corner masking |
| Vibrant text | Complete | Backdrop-aware text color adaptation |

### Previously-Critical Gaps Now Resolved

| Feature | Status | Implementation |
|---------|--------|----------------|
| **Clipping/Overflow** | Complete | `Overflow::Hidden` in Style with scissor rect |
| **Transform Origin** | Complete | `transform_origin: [f32; 2]` normalized [0-1], default center |
| **Gradient Fills** | Complete | Simple: `gradient_start/end/angle`. Advanced: `Gradient` builder with linear/radial/conic, multi-stop (8), Oklab, tile modes |
| **IME Support** | Complete | `ImeEvent`, `ImeState`, `PreeditStyle`, winit/web bridges |
| **Z-Ordering** | Complete | `z_index: f32` in Style for depth ordering |
| **Text Decorations** | Complete | `TextDecoration` with underline/strikethrough, colors, thickness |
| **Text Truncation** | Complete | `TextOverflow::Ellipsis` and `Wrap { max_lines }` |
| **Occlusion Culling** | Complete | `OcclusionTracker` for render graph culling |
| **Cursor Management** | Complete | `CursorStyle` enum, `Style::cursor()`, `ViewTree::hovered_cursor()` |
| **Keyframe Animations** | Complete | `KeyframeAnimation<T>`, `Keyframe<T>`, `Interpolate` trait, per-segment timing |
| **Animation Callbacks** | Complete | `AnimationEvent`, `WithCallbacks` trait, `AnimationSignal` for reactive patterns |

This establishes Lumina as the **only Rust UI framework with backdrop blur and material effects**, and resolves all previously-identified P0 (critical) blockers.

---

## Scope Clarification: Lumina vs lumina-ui

Before analyzing gaps, it's critical to distinguish what belongs in the compositor (Lumina) versus the widget library (lumina-ui):

| Belongs in **Lumina** (Compositor) | Belongs in **lumina-ui** (Widgets) |
|-----------------------------------|-----------------------------------|
| GPU rendering, shaders, pipelines | Text input widgets, buttons |
| Gradient rendering primitives | Rich text editor widget |
| Mask/clipping primitives | Text selection UI |
| Transform origin calculation | Truncation/ellipsis display |
| Cursor shape changing | Cursor positioning in text |
| System theme detection | Theme application to widgets |
| Scroll rendering primitives | Scroll container widget |
| Animation primitives | Animation orchestration |
| Accessibility bridge (AccessKit) | Widget-level a11y semantics |
| Focus state tracking | Tab order, focus ring styling |

**Rule of thumb**: If it's about *rendering pixels*, it belongs in Lumina. If it's about *user interaction patterns*, it belongs in lumina-ui.

---

## Priority Classification

| Priority | Criteria | Timeframe |
|----------|----------|-----------|
| **P0 - Critical** | Blocks production use; no workaround | Immediate |
| **P1 - High** | Major user impact; awkward workarounds exist | Next release cycle |
| **P2 - Medium** | Enhances capability; manual alternatives work | Planned |
| **P3 - Low** | Nice to have; edge cases | Backlog |

---

## P0 - Critical Gaps

**All P0 gaps have been resolved.** See "Recently Completed Features" section above.

Previously-critical gaps that are now complete:
- ✅ **Clipping/Overflow**: `Overflow::Hidden` with scissor rect
- ✅ **Transform Origin**: `transform_origin: [f32; 2]` normalized coordinates
- ✅ **Gradient Fills**: Linear gradients with `gradient_start`, `gradient_end`, `gradient_angle`
- ✅ **IME Support**: Full implementation with `ImeEvent`, `ImeState`, `PreeditStyle`

---

## P1 - High Priority Gaps

These significantly impact user experience but have workarounds.

### 1. Masks (Alpha/Luminosity)

**What's Missing**: Cannot use an arbitrary shape to clip another shape.

**Why It Matters**:
- Reveal animations
- Complex clipping shapes
- Profile picture circles
- Creative effects

**Platform Comparison**:
- Core Animation: `mask` property (another CALayer)
- Windows: CompositionMaskBrush
- CSS: `mask-image`

**Belongs In**: Lumina (compositor primitive)

**Implementation Approach**:
- Render mask to separate texture
- Use stencil buffer or alpha multiplication
- Add `mask: Option<ViewId>` to Style

**Dependencies**: Clipping implementation (now complete)

**Complexity**: High

---

### ~~2. Timing Functions / Easing Curves~~ ✅ RESOLVED

Now implemented via `TimingFunction` enum in `src/math/timing.rs`:
- `TimingFunction::Linear`, `Ease`, `EaseIn`, `EaseOut`, `EaseInOut`
- `CubicBezier` for custom curves (CSS-compatible)
- `TimedAnimation` for fire-and-forget animations with duration
- `lerp_with_timing()` helper for interpolation
- Material Design and Apple presets included

---

### ~~3. Cursor Management~~ ✅ RESOLVED

Now implemented via `CursorStyle` enum in `src/api/cursor.rs`:
- All 34 standard cursor styles from CSS/winit specification
- `Style::cursor(CursorStyle)` builder method
- `ViewTree::hovered_cursor()` for querying current hover cursor
- `CursorStyle::to_winit()` for window integration
- Application calls `window.set_cursor(cursor.to_winit())` in event loop

---

### ~~4. System Theme Detection~~ ✅ RESOLVED

Now implemented via `ColorScheme` enum in `src/platform/desktop/preferences.rs`:
- `ColorScheme::detect()` for querying current system theme
- `ColorScheme::Light` and `ColorScheme::Dark` variants
- `to_winit()` / `from_winit()` for winit integration
- Platform support: macOS, Windows, Linux (XDG Portal + GTK), Web

---

### ~~5. Reduced Motion Preference~~ ✅ RESOLVED

Now implemented via `MotionPreference` enum in `src/platform/desktop/preferences.rs`:
- `MotionPreference::detect()` for querying system preference
- `MotionPreference::NoPreference` and `MotionPreference::Reduce` variants
- `SystemPreferences::detect()` for querying both at once
- Platform support: macOS, Windows, Linux (XDG Portal + GTK), Web

---

### ~~6. Z-Ordering / Layer Ordering~~ ✅ RESOLVED

Now implemented via `z_index: f32` in Style.

---

### ~~7. Text Decorations~~ ✅ RESOLVED

Now implemented via `TextDecoration` with underline/strikethrough support.

---

## P2 - Medium Priority Gaps

Features that enhance Lumina's capabilities significantly.

### 1. 3D Transforms

**What's Missing**: No perspective projection, no 3D rotation.

**Why It Matters**:
- Card flip animations
- Perspective effects (cover flow)
- Rich visual effects
- Modern design trends

**Platform Comparison**:
- Core Animation: `CATransform3D`, `sublayerTransform`
- Windows: 3D visual transforms
- CSS: `transform: perspective() rotateY()`

**Belongs In**: Lumina (compositor primitive)

**Implementation Approach**:
- Add 4x4 transform matrix support
- Implement perspective projection
- Add `perspective` and `rotateX/Y/Z` to Style

**Dependencies**: Transform origin (now complete)

**Complexity**: High

---

### ~~2. Keyframe Animations~~ ✅ RESOLVED

Now implemented via `KeyframeAnimation<T>` in `src/math/keyframe.rs`:
- `Keyframe<T>` type with normalized time (0-1) and value
- `Interpolate` trait for f32, f64, Vec2/3/4, Color, [f32; N]
- Per-segment timing functions (different easing between keyframes)
- `RepeatMode::Once`, `Loop`, `PingPong` with optional repeat count
- `keyframes()` helper for quick creation from (time, value) pairs

---

### ~~3. Animation Events / Callbacks~~ ✅ RESOLVED

Now implemented via `AnimationEvent` and `WithCallbacks` trait in `src/math/animation_events.rs`:
- `AnimationEvent` enum: Started, Completed, Repeated, Updated, Cancelled
- `on_start()`, `on_complete()`, `on_repeat()`, `on_update()`, `on_cancel()` callbacks
- `AnimationSignal` type alias for reactive patterns with Signal system
- `with_events_signal()` to connect animations to Effects
- Works with both `KeyframeAnimation<T>` and `TimedAnimation`

---

### 4. Filters (Post-Processing)

**What's Missing**: Cannot apply saturation, brightness, contrast, etc. to a view and its children.

**Why It Matters**:
- Disabled state (desaturate)
- Focus effects (brightness)
- Artistic effects
- Modern design patterns

**Platform Comparison**:
- Core Animation: CIFilter integration
- Windows: CompositionEffectBrush
- CSS: `filter: saturate() brightness()`

**Belongs In**: Lumina (compositor effect)

**Implementation Approach**:
- Render subtree to texture
- Apply filter shader (blur already exists)
- Add saturate, brightness, contrast shaders

**Dependencies**: Off-screen rendering (already exists)

**Complexity**: Medium

---

### 5. Rich Text Rendering

**What's Missing**: Cannot render text with multiple styles in a single block.

**Why It Matters**:
- Bold/italic within paragraphs
- Syntax highlighting
- Markdown rendering
- Very common requirement

**Belongs In**:
- Lumina: Multiple TextInstance per logical text block
- lumina-ui: Rich text layout/editing widget

**Implementation Approach**:
- cosmic-text supports attributed strings
- Expose run-level styling in TextRenderer
- lumina-ui builds widget on top

**Dependencies**: cosmic-text integration

**Complexity**: Medium

---

### ~~6. Text Decorations~~ ✅ RESOLVED

Now implemented via `TextDecoration` with underline/strikethrough.

---

### 7. Scroll Containers (Rendering Primitives)

**What's Missing**: No scroll offset transform exposed in public API.

**Why It Matters**:
- Long lists
- Overflow content
- Fundamental UI pattern

**Belongs In**:
- Lumina: Clipping (done), scroll offset transform
- lumina-ui: Scroll container widget, momentum scrolling, scrollbars

**Implementation Approach**:
- Clipping is complete (`Overflow::Hidden`)
- Add scroll offset to view transform
- lumina-ui handles scroll physics and chrome

**Dependencies**: Clipping (now complete)

**Complexity**: Low (Lumina part), High (lumina-ui part)

---

### ~~8. Radial/Conic Gradients~~ ✅ RESOLVED

Now implemented via advanced gradient system in `src/backend/gradients.rs`:
- `Gradient::linear(angle)`, `Gradient::radial()`, `Gradient::conic()` builders
- Any number of color stops with `.stop(color, position)`
- Tile modes: `.clamped()`, `.repeating()`, `.mirrored()`
- Perceptual interpolation: `.oklab()` (avoids muddy colors)
- Per-stop easing: `.stop_eased(color, position, easing)`
- `GradientBuffer` for GPU storage, `Material::advanced_gradient(id)`
- 14 golden image tests covering all gradient types

---

## P3 - Low Priority Gaps

Nice-to-have features for completeness.

### 18. Implicit Animations

Auto-animate property changes without explicit animation code.

**Belongs In**: lumina-ui (widget behavior) - not compositor

---

### 19. Animation Groups

Coordinate multiple animations to start/end together.

**Belongs In**: lumina-ui or user code - not compositor primitive

---

### 20. Shared Element Transitions

Hero animations between screens/states.

**Belongs In**: lumina-ui - requires widget identity tracking

---

### 21. Full Vibrant Material System (Option C)

Advanced vibrancy for AR/VR, game UI, and dynamic backdrops.

**Status**: Future consideration. See `FUTURE_VIBRANT_MATERIAL_SYSTEM.md` for details.

**Current Option B is sufficient for**: Desktop apps, mobile apps, web apps, static game UIs

**Option C adds**: Multi-scale sampling, edge detection, temporal coherence, blend modes

**Incremental cost**: ~400 lines, ~8-16 hours work (infrastructure exists from Phase 14)

---

### 22. Reflections

Mirror effects below elements.

**Belongs In**: Lumina (compositor effect) - niche use case

---

### 23. Variable Fonts

Font weight/width axis animation.

**Belongs In**: Lumina (text rendering) - cosmic-text investigation needed

---

### 24. Multi-Window Support

Multiple windows per application.

**Belongs In**: Lumina (platform integration)

---

### 25. Notifications

System notification API.

**Belongs In**: Lumina (platform integration)

---

### 26. Color Profiles / ICC

Color management for professional applications.

**Belongs In**: Lumina (rendering pipeline)

---

### 27. Haptic Feedback

Trackpad/mobile vibration.

**Belongs In**: Lumina (platform integration)

---

### 28. Voice Control / Switch Control

Alternative input methods.

**Belongs In**: Lumina (accessibility) - platform-specific

---

## Features Explicitly Out of Scope for Lumina

These features belong in **lumina-ui**, not the compositor:

| Feature | Why It's lumina-ui |
|---------|-------------------|
| Text input widget | Widget-level interaction pattern |
| Text selection UI | Widget behavior, not rendering |
| Text editing (cursor, insert) | Widget state management |
| Truncation/ellipsis | Widget display behavior |
| Tooltips | Widget overlay system |
| Focus ring styling | Widget theming |
| Tab order management | Widget navigation |
| Form validation | Widget logic |
| Theme presets | Widget styling |
| Scroll container widget | Widget with scroll physics |

---

## Recommended Implementation Order

Based on dependencies and impact:

### ~~Phase A: Foundation~~ ✅ COMPLETE
All foundation features are now implemented:
- ✅ Transform origin
- ✅ Clipping (`Overflow::Hidden`)
- ✅ Z-ordering (`z_index`)

### ~~Phase B: Visual Effects~~ ✅ COMPLETE
- ✅ Gradient fills (linear, radial, conic with multi-stop, Oklab, tile modes)
- ✅ Timing functions
- ✅ Cursor management

### ~~Phase C: Platform Integration~~ ✅ COMPLETE
1. ✅ **System theme detection** - `ColorScheme::detect()`
2. ✅ **Reduced motion preference** - `MotionPreference::detect()`

### Phase D: Advanced Visual
3. **Masks** - High complexity, creative effects
4. **Filters (saturate/brightness)** - Medium complexity, modern effects
5. **3D transforms** - High complexity, rich visuals
6. ~~**Radial/conic gradients**~~ ✅ Complete

### ~~Phase E: Animation Polish~~ ✅ COMPLETE
- ✅ Timing functions (`TimingFunction`, `CubicBezier`, `TimedAnimation`)
- ✅ Keyframe animations (`KeyframeAnimation<T>`, `Interpolate` trait)
- ✅ Animation callbacks (`AnimationEvent`, `WithCallbacks`, `AnimationSignal`)

### Phase F: Scroll & Rich Text
10. **Scroll offset transform** - Low complexity, enables scroll containers
11. **Rich text primitives** - Medium complexity, common need

---

## Impact Summary

| Gap | User Impact | Complexity | Priority | Status |
|-----|-------------|------------|----------|--------|
| Clipping | Blocks scroll containers | Medium | P0 | ✅ Complete |
| Transform origin | Awkward animations | Low-Medium | P0 | ✅ Complete |
| Gradient fills | Missing common pattern | Medium | P0 | ✅ Complete |
| IME | Blocks international use | High | P0 | ✅ Complete |
| Z-ordering | Overlay issues | Low | P1 | ✅ Complete |
| Text decorations | No underline/strikethrough | Low | P1 | ✅ Complete |
| Text truncation | No ellipsis | Low | P1 | ✅ Complete |
| Timing functions | Non-standard animations | Low | P1 | ✅ Complete |
| Cursor management | Unprofessional UX | Low | P1 | ✅ Complete |
| System theme | Missing expected feature | Medium | P1 | ✅ Complete |
| Masks | Limited creative options | High | P1 | ⏳ Remaining |
| Reduced motion | Accessibility gap | Low | P1 | ✅ Complete |
| 3D transforms | Limited visual effects | High | P2 | ⏳ Remaining |
| Keyframe animations | Limited animation patterns | Medium | P2 | ✅ Complete |
| Animation callbacks | No animation sequencing | Medium | P2 | ✅ Complete |
| Radial/conic gradients | Color wheels, spotlights | Medium | P2 | ✅ Complete |
| Filters | Disabled states, effects | Medium | P2 | ⏳ Remaining |

---

## Conclusion

Lumina has a strong foundation with unique features (SDF rendering, backdrop blur with vibrancy, 240Hz physics), and Phase 14's completion establishes it as the **only Rust UI framework with production-ready material effects**.

### ✅ All P0 Critical Gaps Resolved

The following previously-critical blockers are now complete:
1. ✅ Clipping (`Overflow::Hidden`)
2. ✅ Transform origin (normalized coordinates)
3. ✅ Gradient fills (simple 2-color + advanced multi-stop with linear/radial/conic)
4. ✅ IME support (full winit/web integration)
5. ✅ Z-ordering (`z_index` in Style)
6. ✅ Text decorations (underline/strikethrough)
7. ✅ Text truncation (ellipsis, max lines)
8. ✅ Occlusion culling (`OcclusionTracker`)
9. ✅ Timing functions (`TimingFunction` enum, `CubicBezier`, `TimedAnimation`)
10. ✅ Keyframe animations (`KeyframeAnimation<T>`, `Interpolate` trait, per-segment timing)
11. ✅ Animation callbacks (`AnimationEvent`, `WithCallbacks`, `AnimationSignal`)
12. ✅ Advanced gradients (radial, conic, 8-stop, Oklab interpolation, tile modes)

### ⏳ Remaining P1 Gaps for Professional UX

1. **Masks** - Phase 1 (shape masking via `alpha_mask`) complete; texture masks and stencil nesting remaining
2. **HDR Rendering** - `Color` type supports >1.0 values but pipeline clamps to [0,1]; needs Rgba16Float intermediates + tone mapping

### ⏳ Remaining P2 Gaps

1. **3D Transforms** - Perspective projection, rotateX/Y/Z
2. **Filters** - Saturation, brightness, contrast post-processing

### Recommendation

Lumina is now **production-ready for most use cases**. The gradient system now matches or exceeds platform capabilities:

| Feature | CSS | Core Animation | Lumina |
|---------|-----|----------------|--------|
| Linear gradients | ✅ | ✅ | ✅ |
| Radial gradients | ✅ | ✅ | ✅ |
| Conic gradients | ✅ | ✅ | ✅ |
| Multi-stop (8+) | ✅ | ✅ | ✅ any count |
| Repeating/mirror | ✅ | ❌ | ✅ |
| Perceptual (Oklab) | ✅ | ❌ | ✅ |

The remaining gaps are:

1. **Masks** — Phase 1 shape masking done; texture masks and stencil nesting remaining (see `docs/implementation_plans/MASKS_IMPLEMENTATION_PLAN.md`)
2. **HDR Rendering** — High priority; pipeline needs Rgba16Float intermediates + tone mapping (see `docs/implementation_plans/HDR_RENDERING_PLAN.md`)
3. **Post-Processing Filters** — CSS-parity color filters (see `docs/implementation_plans/POST_PROCESSING_FILTERS_PLAN.md`)
