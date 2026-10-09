# Compositor Feature Matrix

> **Last Updated:** 2026-07-20

Comprehensive comparison of Lumina's compositor capabilities against industry-standard compositing systems.

## Comparison Targets

| Platform | Compositor | Notes |
|----------|------------|-------|
| macOS/iOS | Core Animation (CALayer) | Gold standard for desktop/mobile compositing |
| iOS | UIKit/SwiftUI | Mobile-optimized with gesture/haptics |
| Windows | Windows.UI.Composition | Modern Windows visual layer |
| Android | RenderThread/Compose | Material Design effects |
| Rust | Iced, egui, Slint, Floem | API design reference |

## Status Legend

| Symbol | Meaning |
|--------|---------|
| :white_check_mark: | Fully implemented |
| :large_orange_diamond: | Partial/basic implementation |
| :x: | Not implemented |
| :grey_question: | Unknown/needs investigation |

---

## A. Visual Effects & Rendering

| Feature | Lumina | Core Animation | Windows.UI.Comp | Notes |
|---------|--------|----------------|-----------------|-------|
| **Backdrop blur** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Multi-pass Gaussian/Kawase/DualFilter with configurable sigma |
| **Drop shadows** | :white_check_mark: | :white_check_mark: | :white_check_mark: | SDF-based analytical shadows |
| **Corner radius** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Per-corner radius support |
| **Borders** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Width and color |
| **Opacity** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Alpha compositing |
| **Blend modes** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Normal, Additive, Multiply, Screen (missing: Overlay, Soft Light, Difference, etc.) |
| **Masks** | :x: | :white_check_mark: | :white_check_mark: | Alpha/luminosity masks for clipping |
| **Gradient fills** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Linear/radial/conic, 8-stop, Oklab interpolation, tile modes |
| **Image rendering** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Basic texture support, needs scaling modes |
| **Filters** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Blur complete; saturation/brightness/contrast planned |
| **3D transforms** | :x: | :white_check_mark: | :white_check_mark: | Perspective, rotation, sublayerTransform |
| **Reflections** | :x: | :white_check_mark: | :large_orange_diamond: | Mirror effects |
| **Vibrancy/Materials** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Apple-style frosted glass, vibrant dark, ultra-thin, thick presets |
| **HDR content** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Color type supports wide gamut, rendering pipeline needs work |
| **SDF distortion** | :white_check_mark: | :x: | :x: | Unique to Lumina - wobbly/hand-painted edges |
| **Texture overlays** | :white_check_mark: | :large_orange_diamond: | :large_orange_diamond: | Grunge/material textures |
| **Per-region blur** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Up to 16 simultaneous backdrop regions |
| **Rounded blur regions** | :white_check_mark: | :white_check_mark: | :white_check_mark: | SDF corner masking for backdrop regions |
| **Vibrant text** | :white_check_mark: | :white_check_mark: | :large_orange_diamond: | Backdrop-aware text color adaptation |

### Lumina Advantages
- **SDF-based rendering**: Analytical shadows and effects, resolution-independent
- **Distortion effects**: Built-in wobbly/hand-painted edge effects (unique feature)
- **Texture overlays**: First-class grunge/material texture blending
- **Three blur algorithms**: Gaussian (quality), Kawase (balanced), DualFilter (fast)
- **Material presets**: Apple-style frosted glass, vibrant dark, ultra-thin, thick
- **Linear color space**: Proper blending without dark halos
- **Noise dithering**: Anti-banding for smooth gradients

### Core Animation Advantages
- **Comprehensive filter chain**: CIFilter integration for image processing
- **3D layer hierarchies**: CATransformLayer for true 3D scenes
- **Masks**: Arbitrary alpha masks, masksToBounds

---

## B. Animation System

| Feature | Lumina | Core Animation | Windows.UI.Comp | Notes |
|---------|--------|----------------|-----------------|-------|
| **Spring physics** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Physically-based springs (240Hz physics loop) |
| **Timing functions** | :white_check_mark: | :white_check_mark: | :white_check_mark: | `TimingFunction` enum, `CubicBezier`, CSS-compatible |
| **Timed animations** | :white_check_mark: | :white_check_mark: | :white_check_mark: | `TimedAnimation` with duration, retarget, reverse |
| **Keyframe animations** | :white_check_mark: | :white_check_mark: | :white_check_mark: | `KeyframeAnimation<T>`, per-segment timing, repeat modes |
| **Animation groups** | :x: | :white_check_mark: | :white_check_mark: | Coordinated animation sets |
| **Implicit animations** | :x: | :white_check_mark: | :white_check_mark: | Auto-animate property changes |
| **Interruptible animations** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Spring-based + timed retarget |
| **Animation events** | :white_check_mark: | :white_check_mark: | :white_check_mark: | `AnimationEvent`, `WithCallbacks`, `AnimationSignal` |
| **Stagger/sequence** | :x: | :white_check_mark: | :white_check_mark: | Sequential orchestration |
| **Shared element transitions** | :x: | :white_check_mark: | :white_check_mark: | Hero animations between screens |
| **Physics simulations** | :x: | :large_orange_diamond: | :x: | Gravity, friction, collision |
| **Expression animations** | :x: | :x: | :white_check_mark: | Windows-specific declarative animations |
| **State interpolation** | :white_check_mark: | :x: | :x: | 240Hz physics with render interpolation |

### Lumina Advantages
- **Decoupled physics**: 240Hz simulation separate from render (smooth motion)
- **State interpolation**: Sub-frame accuracy for high refresh displays
- **Dual animation systems**: Springs for interactive, timed for triggered animations
- **Material Design presets**: Built-in easing curves matching platform conventions

### Core Animation Advantages
- **Implicit animations**: Property changes auto-animate with CATransaction
- **Animation composition**: Layer tree animates in parallel

---

## C. Layout & Positioning

| Feature | Lumina | Core Animation | Windows.UI.Comp | Notes |
|---------|--------|----------------|-----------------|-------|
| **Flexbox** | :white_check_mark: | :x: | :x: | Via Taffy integration |
| **Grid** | :large_orange_diamond: | :x: | :x: | Taffy supports CSS Grid |
| **Absolute positioning** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Position relative to parent via `Position::Absolute` |
| **Z-ordering** | :white_check_mark: | :white_check_mark: | :white_check_mark: | `z_index` in Style for depth ordering |
| **2D Transforms** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Scale, rotate, skew |
| **Transform origin** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Normalized [0-1] coordinates, default center |
| **Clipping** | :white_check_mark: | :white_check_mark: | :white_check_mark: | `Overflow::Hidden` with scissor rect |
| **Scroll containers** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Clipping ready; scroll offset API planned |
| **Safe area insets** | :x: | :white_check_mark: | :x: | iOS notch/home indicator |
| **RTL support** | :x: | :white_check_mark: | :white_check_mark: | Right-to-left layout |

### Lumina Advantages
- **Modern layout engine**: Flexbox/Grid via Taffy (Core Animation has none)
- **Pure Rust**: No FFI, no platform dependencies for layout
- **Transform origin**: Normalized coordinates [0,0] to [1,1] with center default

### Remaining Gaps
- **Scroll containers**: Clipping exists, needs scroll offset + momentum physics
- **RTL support**: Required for international markets

---

## D. Input & Interaction

| Feature | Lumina | Core Animation | Windows.UI.Comp | Notes |
|---------|--------|----------------|-----------------|-------|
| **Mouse events** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Click, move, enter/leave |
| **Touch events** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Basic via platform module |
| **Keyboard events** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Key down/up, modifiers |
| **Focus management** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Focus/blur events |
| **Scroll events** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Wheel, trackpad |
| **Drag and drop** | :white_check_mark: | :white_check_mark: | :white_check_mark: | File/data transfer |
| **Pointer capture** | :white_check_mark: | :white_check_mark: | :white_check_mark: | For drag operations |
| **Hit testing** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Point-in-bounds |
| **Gesture recognition** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Basic in platform module |
| **Hover states** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Mouse enter/leave |
| **Context menus** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Handler only, not native |
| **IME support** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Full: ImeEvent, ImeState, PreeditStyle, winit/web bridges |
| **Cursor management** | :white_check_mark: | :white_check_mark: | :white_check_mark: | `CursorStyle` enum (37 variants), `Style::cursor()`, `ViewTree::hovered_cursor()` |
| **Haptic feedback** | :x: | :white_check_mark: | :white_check_mark: | Mobile/trackpad |

### Lumina Advantages
- **Event result system**: Explicit propagation control (Consume, Propagate, Capture, Release)
- **Double-click handling**: Built-in click count tracking
- **Full IME support**: Composition events, preedit styling, winit and web bridges

### Remaining Gaps
- ~~Cursor management~~ ✅ Resolved

---

## E. Text Rendering

| Feature | Lumina | Core Animation | Windows.UI.Comp | Notes |
|---------|--------|----------------|-----------------|-------|
| **Text shaping** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Via cosmic-text |
| **Font loading** | :white_check_mark: | :white_check_mark: | :white_check_mark: | System and custom fonts |
| **Rich text** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Single style per block; multi-style planned |
| **Text selection** | :x: | :white_check_mark: | :white_check_mark: | Click-drag selection (lumina-ui) |
| **Text editing** | :x: | :white_check_mark: | :white_check_mark: | Cursor, insertion (lumina-ui) |
| **Line breaking** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Unicode algorithm |
| **Truncation** | :white_check_mark: | :white_check_mark: | :white_check_mark: | `TextOverflow::Ellipsis` and `Wrap { max_lines }` |
| **Vertical text** | :x: | :white_check_mark: | :large_orange_diamond: | CJK vertical writing |
| **Text decorations** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Underline/strikethrough with color, thickness, offset |
| **Variable fonts** | :grey_question: | :white_check_mark: | :white_check_mark: | Font weight/width axes (cosmic-text investigation needed) |
| **Vibrant text** | :white_check_mark: | :white_check_mark: | :large_orange_diamond: | Backdrop-adaptive text colors |
| **SDF text** | :white_check_mark: | :x: | :x: | Resolution-independent via MTSDF, `.scalable()` API |

### Lumina Advantages
- **cosmic-text**: Modern, pure-Rust text shaping from System76
- **Glyph atlas**: Efficient GPU text rendering (raster and SDF)
- **Vibrant text**: Backdrop-aware text color adaptation
- **Text decorations**: Full underline/strikethrough with styling options
- **SDF text**: Resolution-independent rendering for animated/zoomed text

### Remaining Gaps
- **Rich text**: Multi-style per block (multiple TextInstance needed)
- **Text selection/editing**: Widget-level (lumina-ui scope)

---

## F. Platform Integration

| Feature | Lumina | macOS | Windows | Notes |
|---------|--------|-------|---------|-------|
| **Native menus** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Via muda crate |
| **System tray** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Via tray-icon crate |
| **File dialogs** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Via rfd crate |
| **Clipboard** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Via arboard crate |
| **Notifications** | :x: | :white_check_mark: | :white_check_mark: | System notifications |
| **Window management** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Basic via winit |
| **Multi-window** | :x: | :white_check_mark: | :white_check_mark: | Multiple windows per app |
| **Display detection** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Basic DPI support |
| **Color profiles** | :x: | :white_check_mark: | :white_check_mark: | ICC profile support |
| **Power management** | :x: | :white_check_mark: | :white_check_mark: | Battery status |
| **System theme** | :white_check_mark: | :white_check_mark: | :white_check_mark: | `ColorScheme::detect()` — macOS, Windows, Linux, Web |
| **Reduced motion** | :white_check_mark: | :white_check_mark: | :white_check_mark: | `MotionPreference::detect()` — honors system preference |
| **Reduced transparency** | :white_check_mark: | :white_check_mark: | :large_orange_diamond: | Accessibility mode for backdrop blur |

### Gaps
- **System theme detection**: Very common requirement for modern apps
- **Multi-window**: Required for some application types
- **Notifications**: Common desktop feature

---

## G. Performance & Optimization

| Feature | Lumina | Core Animation | Windows.UI.Comp | Notes |
|---------|--------|----------------|-----------------|-------|
| **Damage tracking** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Partial redraw |
| **Instance batching** | :white_check_mark: | :white_check_mark: | :white_check_mark: | GPU instancing |
| **Render caching** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Bind group caching |
| **Off-screen buffers** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Render to texture |
| **Occlusion culling** | :white_check_mark: | :white_check_mark: | :white_check_mark: | `OcclusionTracker` skips fully occluded layers |
| **Async rendering** | :x: | :white_check_mark: | :white_check_mark: | Non-blocking render |
| **Memory budgets** | :x: | :white_check_mark: | :white_check_mark: | Texture/buffer limits |
| **Profiling hooks** | :white_check_mark: | :white_check_mark: | :white_check_mark: | wgpu-profiler GPU pass timestamps, frame profiler + overlay, devtools wire protocol |
| **Buffer pooling** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Reusable instance buffers |
| **Region blur pool** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Texture arrays for per-region blur |
| **Pipeline pre-warming** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Compile shaders at init, not first use |

### Lumina Advantages
- **wgpu-based**: Modern GPU abstraction with explicit resource management
- **Buffer pooling**: Zero allocation in hot render path
- **Region blur pool**: Efficient texture array management for multi-region blur
- **Occlusion culling**: Skip wallpaper when fullscreen window covers it
- **Pipeline pre-warming**: No first-frame shader compilation stutter

### Remaining Gaps
- **Async rendering**: Non-blocking render submission
- **Memory budgets**: Automatic texture/buffer limits

---

## H. Accessibility

| Feature | Lumina | macOS (VoiceOver) | Windows (Narrator) | Notes |
|---------|--------|-------------------|-------------------|-------|
| **Screen reader** | :white_check_mark: | :white_check_mark: | :white_check_mark: | Via AccessKit |
| **Keyboard navigation** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Focus system exists |
| **Focus indicators** | :large_orange_diamond: | :white_check_mark: | :white_check_mark: | Inspector shows focus |
| **High contrast** | :x: | :white_check_mark: | :white_check_mark: | Accessibility mode |
| **Reduced motion** | :white_check_mark: | :white_check_mark: | :white_check_mark: | `MotionPreference::detect()` |
| **Voice control** | :x: | :white_check_mark: | :white_check_mark: | Voice-driven input |
| **Switch control** | :x: | :white_check_mark: | :white_check_mark: | Alternative input |
| **Reduced transparency** | :white_check_mark: | :white_check_mark: | :large_orange_diamond: | Disables/reduces backdrop blur |

### Lumina Advantages
- **AccessKit integration**: Cross-platform accessibility bridge
- **Web ARIA support**: Browser accessibility via web module
- **Reduced transparency**: Built-in support for accessibility preference

### Remaining Gaps
- ~~Reduced motion~~ ✅ Resolved — `MotionPreference::detect()`
- **High contrast**: Important for visual accessibility

---

## I. Rust Ecosystem Comparison

| Feature | Lumina | Iced | egui | Slint | Floem |
|---------|--------|------|------|-------|-------|
| **Rendering mode** | Retained | Retained | Immediate | Retained | Retained |
| **Layout** | Flexbox/Grid | Flexbox | Immediate | Declarative | Flexbox/Grid (taffy) |
| **Animation** | Spring physics | None built-in | None built-in | Built-in | Built-in (style transitions + keyframes) |
| **Backdrop blur** | :white_check_mark: | :x: | :x: | :x: | :x: |
| **Vibrancy/Materials** | :white_check_mark: | :x: | :x: | :x: | :x: |
| **Text shaping** | cosmic-text | cosmic-text | epaint | i-slint | parley (main) |
| **Accessibility** | AccessKit | AccessKit (WIP) | :x: | AccessKit | :x: |
| **IME support** | :white_check_mark: | :x: | Partial | :white_check_mark: | Partial |
| **Gradients** | :white_check_mark: | :white_check_mark: | :white_check_mark: | :white_check_mark: | :large_orange_diamond: |
| **3D transforms** | :x: | :x: | :x: | :x: | :x: |
| **Per-region blur** | :white_check_mark: | :x: | :x: | :x: | :x: |
| **SDF text** | :white_check_mark: | :x: | :x: | :x: | :x: |
| **Text decorations** | :white_check_mark: | :large_orange_diamond: | :large_orange_diamond: | :white_check_mark: | :x: |
| **GPU pass profiling** | :white_check_mark: | :x: | :x: | :x: | :x: |
| **Frame/CPU profiling** | :white_check_mark: | :white_check_mark: | :white_check_mark: | :x: | :x: |
| **Element inspector** | :white_check_mark: | :x: | :large_orange_diamond: | :large_orange_diamond: | :white_check_mark: |
| **Render debug overlays** | :white_check_mark: | :x: | :x: | :x: | :x: |
| **Time-travel debugging** | :large_orange_diamond: | :white_check_mark: | :x: | :x: | :x: |
| **Hot reload** | :large_orange_diamond: | :x: | :x: | :white_check_mark: | :x: |
| **Remote debug protocol** | :white_check_mark: | :x: | :x: | :x: | :x: |
| **Web (wasm) deploy** | :white_check_mark: | :large_orange_diamond: | :white_check_mark: | :large_orange_diamond: | :large_orange_diamond: |
| **Web accessibility** | :white_check_mark: | :x: | :x: | :x: | :x: |
| **Android deploy** | :x: | :x: | :large_orange_diamond: | :white_check_mark: | :x: |
| **iOS deploy** | :x: | :x: | :large_orange_diamond: | :white_check_mark: | :x: |

Floem column verified against its main branch, 2026-07-19: no accesskit dependency
(their issue #8, open since 2023); IME works with an open bug tail (editor
delete-composed-text unimplemented); gradients only via a raw `peniko::Brush`
background, no styling props; text shaping is cosmic-text in released 0.2.0,
parley on main.

Tooling rows surveyed 2026-07-19. What each cell means:

- **GPU pass profiling** — per-pass GPU execution timing via timestamp queries,
  exposed as an app-facing API. Lumina: `gpu-profiler` feature wrapping
  wgpu-profiler (`compositor/gpu_timestamps.rs`). No Rust UI framework offers
  this to applications; Vello integrates wgpu-profiler, but only in its own
  dev/example harness.
- **Frame/CPU profiling** — Lumina: `profiler` feature, 300-frame ring buffer
  with p95 stats, in-engine overlay. Iced: Comet companion app (F12) with
  presentation metrics (0.14). egui: one-line puffin flamegraph integration.
- **Element inspector** — runtime widget-tree picking with layout/style data.
  Lumina: F12 inspector (`tools/inspector.rs`) plus serializable wire protocol.
  egui: partial — hover-callstack + `inspection` feature, no tree navigation.
  Slint: partial — element selection/outline lives in the design-time
  live-preview, not in a running app. Floem: browser-devtools-style Element
  inspector.
- **Render debug overlays** — shader-side diagnostics (Lumina: z-index heatmap,
  render-layer, material-id, SDF wireframe via `DebugOverlayMode`).
- **Time-travel debugging** — Iced 0.14 replays full application message
  history. Lumina: partial — physics recorder + timeline scrubber replays
  animation/spring state, not app state.
- **Hot reload** — Lumina: partial — theme files only (`tools/hot_reload.rs`).
  Slint: full live-preview of `.slint` UI without restart.
- **Remote debug protocol** — Lumina: WebSocket devtools server (lumina-devtools)
  streaming tree diffs/frame captures/tracing spans, plus an MCP server so AI
  agents can launch, inspect, drive, and screenshot an app. Nothing comparable
  exists in the ecosystem.

GPUI (Zed) is not a column here but is the nearest inspector comparator: debug
builds ship element picking with live style manipulation and jump-to-code, but
its profiling is CPU task timing only — no GPU timestamps.

Deploy-target rows surveyed 2026-07-20. What each cell means:

- **Web (wasm) deploy** — the browser as a documented, supported target, not
  "it compiles." Lumina: first-class — bundled fonts, canvas sizing,
  WebGPU-strict shaders, WebIme, all CI-gated on `wasm32-unknown-unknown`.
  egui: the only real peer — eframe's web runtime (WebGL2/WebGPU) is a primary
  deployment story; egui.rs itself runs as wasm. Iced: partial — the README
  lists "the Web" but the DOM runtime (`iced_web`) was abandoned years ago and
  what remains is the winit+wgpu path with no dedicated web docs. Slint:
  partial by their own admission — canvas+WebGL via FemtoVG, Rust only, docs
  say "currently not recommended for building general-purpose web
  applications." Floem: experimental, initial support only (their PR #527).
  Honest caveat in the other direction: egui reaches WebGL2-only browsers;
  Lumina is WebGPU-only, so egui runs where we don't until WebGPU rollout
  completes (Firefox stable is still partial).
- **Web accessibility** — screen-reader support in the browser build. Lumina:
  ARIA bridge (`a11y/web.rs`), no feature flag needed on wasm. No competitor
  has any: AccessKit ships no web adapter (egui, Iced inherit that gap), and
  Slint's docs state screen readers are unavailable in the browser. As far as
  we can verify, Lumina is the only Rust GPU UI stack with browser
  accessibility — pair this row with the wasm row; egui passes one, fails the
  other.
- **Android / iOS deploy** — Slint is the only framework that genuinely ships
  mobile: platform guides for both, safe-area + virtual-keyboard insets
  (improved in 1.15, 2026-02), Rust + C++ on Android, Rust-only on iOS; both
  ports NLnet-funded. egui: partial — eframe merged Android plumbing
  (emilk/egui#5318, 2024-12: you thread `AndroidApp` through `NativeOptions`
  yourself; the example ignores status/navigation bars) and lists mobile in
  its docs, but iOS as a packaged target is still an open request
  (emilk/egui#3117). Iced: community scaffolding only (mobile support is
  iced-rs/iced#302, open since 2020). Floem and GPUI: desktop only. For
  Lumina the gap is platform integration (safe areas, lifecycle, keyboard
  insets — WebIme already covers a slice), not rendering: winit is the same
  windowing layer egui's Android path rides on.

### Lumina Differentiators
1. **Backdrop blur**: No other Rust UI framework has this
2. **Vibrancy/Materials**: Apple-style material effects (unique in Rust ecosystem)
3. **Per-region blur**: Up to 16 simultaneous blur regions with rounded corners
4. **240Hz physics**: Decoupled simulation with interpolation
5. **SDF effects**: Resolution-independent rendering with stylized effects
6. **SDF text**: Resolution-independent text that stays sharp at any size
7. **Full IME**: Complete CJK input with preedit styling
8. **Compositor-first**: Designed as infrastructure for framework authors
9. **GPU pass profiling**: App-facing per-pass GPU timestamps (no other Rust UI framework has this)
10. **Agent-drivable devtools**: WebSocket wire protocol + MCP server for automated visual testing
11. **Accessible web deploy**: first-class wasm target *with* an ARIA bridge and web IME — every competitor fails at least one half

---

## J. Substrate Comparison: SDF Quads vs Vello Sparse Strips

Surveyed 2026-07-20. Vello's sparse-strips renderers are the most credible
alternative substrate to SDF-quad compositing in the Rust ecosystem — not
because they do what Lumina does, but because they solve the one problem SDF
quads structurally can't: arbitrary vector paths with analytic antialiasing,
on everything from no-GPU hardware to WebGL2.

**The architecture.** Sparse strips (vello#670, Stampfl's master's thesis)
flatten and bin paths into 4×4 tiles, sort them, and merge them into *strips*:
a run-length-compressed rendering that stores antialiased alpha only at path
boundaries while solid interiors become sparse fill spans. Memory scales with
boundary length, not bounding-box area, and the strip IR is backend-neutral —
three renderers share one geometry core:

| Renderer | Execution | Requirements | Status (2026-07) |
|----------|-----------|--------------|------------------|
| `vello_cpu` | All CPU; SSE/AVX, NEON, WASM SIMD; u8 + f32 pipelines; optional multithreading | None | 0.0.9 — "ready for production use cases"; filters experimental; API unstable |
| `vello_hybrid` | CPU strip generation, GPU fragment-shader compositing | WebGL2 or wgpu (no compute shaders) | 0.0.9 — "roughly beta quality"; perf work ongoing |
| `vello` classic | Full GPU compute pipeline | WebGPU-class compute; wgpu 29 | 0.9.0 — maintained; converging onto the strip IR (compute-shader strip generation in progress) |

On Linebender's Blend2D benchmark fork, `vello_cpu` places second to Blend2D
in many tests, often beating Skia and Cairo — remarkable for pure Rust.
Momentum signals: Google Fonts funding, releases every ~6–10 weeks, Glifo
split out as a renderer-independent glyph library, and adoption through two
abstraction layers (Masonry/Xilem via `imaging` runs GPU-optional on
`vello_cpu`; Blitz supports the sparse-strips backends).

**Opposite bets.** Lumina's SDF quads bet that UI is overwhelmingly analytic
shapes: one instanced draw call, 140 bytes/element, zero CPU geometry per
frame, free shape animation (a corner radius is a uniform, not a re-flatten).
Cost: anything outside the five SDFs — arbitrary Béziers, SVG icons, dashed
strokes, `clip-path: path(...)` — is outside the substrate. Sparse strips bet
on generality: any path, exact fill rules, best-in-class AA. Cost: CPU-side
flattening/strip generation whenever geometry changes, and per-frame cost
scales with path complexity rather than instance count.

**Why this is not (yet) an existential threat.** Vello is a renderer, not a
compositor. Backdrop blur, materials, damage tracking, blit-scrolling,
color-space-correct compositing, spring-driven per-view transforms,
accessibility bridging — all out of scope for every Vello tier; its filters
are experimental and per-layer, not backdrop-sampling. A framework adopting
`vello_hybrid` still has to build everything in Lumina's compositor layer.
The bets also compose: strip output is "spans + alpha strips," which could
feed Lumina as a vector-path lane (the polygon-buffer / color-glyph-lane
pattern) when CSS parity demands `clip-path: path()` or SVG. The honest gap
in the other direction: `vello_cpu` gives the ecosystem a no-GPU fallback
story that Lumina currently has no answer to.

**Watch items:** GPU-compute strip generation landing (removes hybrid's CPU
geometry cost, unifies the tiers); API stabilization past 0.0.x; filters
leaving experimental; Glifo as a shared glyph-rendering comparator for our
cosmic-text/COLRv1 plans.

---

## Summary

### Lumina Strengths
1. Modern SDF-based rendering with analytical shadows
2. **Backdrop blur with vibrancy** (unique among Rust frameworks)
3. **Apple-style material presets** (frosted glass, vibrant dark, ultra-thin, thick)
4. **Per-region blur with rounded corners** (up to 16 regions)
5. **Three blur algorithms** (Gaussian, Kawase, DualFilter)
6. **Vibrant text** with backdrop-aware color adaptation
7. Decoupled 240Hz physics simulation
8. Pure Rust with no C dependencies
9. Flexbox/Grid layout via Taffy
10. AccessKit accessibility integration
11. Stylized effects (distortion, texture overlays)
12. Reduced transparency accessibility support
13. **Linear gradients** with angle control
14. **Full IME support** for CJK input
15. **Text decorations** (underline, strikethrough)
16. **Text truncation** (ellipsis, max lines)
17. **Transform origin** for proper rotation animations
18. **Clipping/overflow** for scroll containers
19. **Z-ordering** for layer management
20. **Occlusion culling** for performance
21. **SDF text** for resolution-independent rendering
22. **GPU pass profiling** via wgpu-profiler timestamps (unique among Rust UI frameworks)
23. **Agent-drivable devtools** — WebSocket protocol + MCP server (unique in the ecosystem)

### Remaining Gaps for Production Use
1. **Masks**: Required for reveal animations, profile circles (Phase 1 shape masking done; texture masks remaining)
2. **3D transforms**: Needed for card flips, perspective effects
3. **Post-processing filters**: Saturate, brightness, contrast (CSS parity)
4. **HDR rendering**: Pipeline clamps to [0,1]; needs Rgba16Float intermediates + tone mapping

### Recently Resolved (since initial analysis)
- ~~Timing functions~~ → `TimingFunction`, `CubicBezier`, CSS-compatible
- ~~Cursor management~~ → `CursorStyle` (37 variants)
- ~~System theme detection~~ → `ColorScheme::detect()`
- ~~Reduced motion~~ → `MotionPreference::detect()`
- ~~Keyframe animations~~ → `KeyframeAnimation<T>` with per-segment timing
- ~~Animation events~~ → `AnimationEvent`, `WithCallbacks`, `AnimationSignal`
- ~~Radial/conic gradients~~ → Full gradient system with Oklab, tile modes, any number of stops

### Nice-to-Have Features
1. Animation groups and sequencing
2. Shared element transitions
3. Multi-window support
4. Notifications
5. High contrast mode support
6. Android/iOS deploy targets (Slint is the only Rust competitor shipping these; the work is platform integration, not rendering)

---

## References

- [Core Animation Programming Guide](https://developer.apple.com/library/archive/documentation/Cocoa/Conceptual/CoreAnimation_guide/)
- [Windows.UI.Composition](https://learn.microsoft.com/en-us/windows/uwp/composition/)
- [WWDC23: Animate with Springs](https://developer.apple.com/videos/play/wwdc2023/10158/)
- [WWDC24: Enhance UI animations](https://developer.apple.com/videos/play/wwdc2024/10145/)
- [2025 Survey of Rust GUI Libraries](https://www.boringcactus.com/2025/04/13/2025-survey-of-rust-gui-libraries.html)
- [Iced GitHub](https://github.com/iced-rs/iced)
- [egui GitHub](https://github.com/emilk/egui)
- [Slint](https://slint-ui.com/)
- [Floem GitHub](https://github.com/lapce/floem)

Substrate comparison sources (section J):

- [Sparse strip path rendering — vello#670](https://github.com/linebender/vello/issues/670)
- [vello_cpu docs](https://docs.rs/vello_cpu/latest/vello_cpu/) / [vello_hybrid docs](https://docs.rs/vello_hybrid/latest/vello_hybrid/)
- [Vello releases](https://github.com/linebender/vello/releases)
- [Linebender in 2026 Q1](https://linebender.org/blog/tmil-25/), [December 2025](https://linebender.org/blog/tmil-24/), [July 2025 (vello_cpu benchmarks)](https://linebender.org/blog/tmil-19/)

Tooling row sources:

- [Iced 0.14 release notes (Comet, time travel)](https://github.com/iced-rs/iced/releases)
- [puffin_egui (egui CPU flamegraphs)](https://github.com/EmbarkStudios/puffin/tree/main/puffin_egui)
- [Slint 1.13 live-preview](https://slint.dev/blog/slint-1.13-released)
- [GPUI inspector README](https://github.com/zed-industries/zed/blob/main/crates/inspector_ui/README.md)
- [wgpu-profiler](https://github.com/Wumpf/wgpu-profiler)

Deploy-target row sources:

- [Slint mobile platform docs](https://docs.slint.dev/latest/docs/slint/guide/platforms/mobile/general/)
- [Slint 1.15 release (safe-area/keyboard insets)](https://slint.dev/blog/slint-1.15-released)
- [Slint web platform docs ("not recommended for general-purpose web applications")](https://docs.slint.dev/latest/docs/slint/guide/platforms/web/)
- [NLnet: Slint on iOS](https://nlnet.nl/project/SlintiOS/) / [Slint port for Android](https://nlnet.nl/project/SlintAndroid/)
- [eframe docs (platform list)](https://docs.rs/eframe/latest/eframe/)
- [eframe Android support PR — emilk/egui#5318](https://github.com/emilk/egui/pull/5318)
- [egui iOS native target request — emilk/egui#3117](https://github.com/emilk/egui/issues/3117)
- [Iced mobile support — iced-rs/iced#302](https://github.com/iced-rs/iced/issues/302)
- [iced_web (abandoned DOM runtime)](https://github.com/iced-rs/iced_web)
- [Floem initial wasm support — lapce/floem#527](https://github.com/lapce/floem/releases)
