# Claude Code Context for Lumina

This file provides context for AI assistants working on the Lumina project. Keep this file updated as the project evolves.

## Why Lumina Exists

The Rust UI ecosystem has come a long way. Projects like Iced, egui, Slint, Dioxus, and many others have done tremendous work—each solving real problems, each pushing the ecosystem forward. Thanks to their efforts, building UIs in Rust is more viable today than it's ever been.

But there's a pattern: every framework ends up reimplementing the same low-level rendering infrastructure. GPU pipelines, text shaping, blur effects, accessibility bridges—these hard problems get solved independently by each team, duplicating effort that could be shared.

**Lumina aims to be that shared foundation.**

We're building the compositor layer—the rendering infrastructure that handles GPU acceleration, visual effects, text, and accessibility—so framework authors can focus on what makes their projects unique: the declarative APIs, state management, and developer experience that users actually interact with.

This is infrastructure designed to outlast any individual contributor—battle-tested, foundation-ready, built to be a reliable dependency for the broader ecosystem.

## The Mission

### What We're Building

Lumina is a high-performance, pure Rust UI compositor targeting 120fps+ rendering. It's the foundational layer that UI frameworks build upon—handling the hard problems (GPU acceleration, text shaping, accessibility, high-refresh displays) so developers can focus on their applications.

### Who We're Building For

We're building for the people doing the hard work across the Rust UI ecosystem:

- **Framework authors** (Iced, Dioxus, egui, Slint, and others) who could benefit from shared rendering infrastructure instead of reimplementing it independently
- **Application developers** who want to build on a solid foundation without worrying about low-level rendering details
- **Linux users** who deserve the same visual quality that other platforms enjoy—projects like COSMIC are proving this is achievable
- **The broader Rust community** which benefits when foundational infrastructure is shared, maintained, and reliable

### The Quality Bar

We aspire to the level of polish users experience on the best platforms—macOS, iOS, modern Android. Not because those platforms are perfect, but because they demonstrate what's achievable when UI is treated as a first-class concern:

- Silky 120fps animations
- Proper HiDPI that just works
- Real-time blur and backdrop effects
- Pixel-perfect typography
- Accessibility built in, not bolted on

This bar is ambitious, but projects like COSMIC, Iced, and others have shown that the Rust ecosystem can achieve this level of quality. We're aiming to make it easier by handling the rendering layer well.

## Lumina vs lumina-ui

Lumina is a **compositor**, not a widget toolkit. When evaluating whether a feature belongs in Lumina or the companion crate **lumina-ui**, use this guide:

| Belongs in **Lumina** | Belongs in **lumina-ui** |
|-----------------------|--------------------------|
| GPU rendering, shaders, pipelines | Buttons, text inputs, dropdowns |
| Text shaping & glyph atlas | Tooltips, popovers, modals |
| Layout engine (Taffy integration) | Form validation, input masking |
| Backdrop blur, shadows, effects | Theming, style presets |
| Accessibility bridges (AccessKit/ARIA) | Widget-level a11y semantics |
| Platform input (keyboard, mouse, touch) | Focus management, tab order |
| File dialogs, clipboard, system tray | File pickers with preview |
| Keyboard shortcut registry | Context menus, command palettes |
| IME composition state | Text input widget with cursor |
| Spring physics, animation curves | Animated transitions between widget states |

**Rule of thumb:** If it's about *how* pixels get to the screen, it's Lumina. If it's about *what* the user interacts with, it's lumina-ui.

**Example:** Phase 10 originally included "10.7: Tooltip system" but this was moved to lumina-ui because tooltips involve state management (hover delays, positioning logic), rendering (styled containers), and theming—all widget concerns, not compositor infrastructure.

When proposing new features, explicitly consider whether they belong in lumina-ui instead.

## Core Principles

### 1. Excellence Over Expedience

Every detail matters. Anti-aliasing quality. Frame pacing. Text rendering. Animation curves. These aren't nice-to-haves—they're the difference between UI that feels premium and UI that feels like a compromise.

When faced with a choice between "good enough" and "correct," choose correct. When faced with a choice between "fast to implement" and "fast to run," choose fast to run. Users will interact with this code millions of times; the extra effort compounds.

### 2. Linux First, Not Linux Also

Linux/Vulkan is the **primary** target. Not an afterthought. Not "also supported." First-class.

This means:
- SteamOS/Steam Deck is a priority deployment target
- Wayland-native architecture (no X11 assumptions)
- DRM/KMS support for embedded and kiosk (Phase 9)
- Tested on real Linux hardware, not just CI containers

### 3. Reliability as a Feature

Lumina is infrastructure. It should disappear. When developers build on Lumina, UI rendering becomes a solved problem—they don't debug compositor issues, don't chase rendering glitches, don't wait for platform support.

This requires:
- **Memory Safety**: Pure Rust with `#![deny(unsafe_code)]` in public API
- **Predictable Behavior**: Every operation succeeds or returns a clear, actionable error
- **Exhaustive Testing**: 100% coverage target—if it's not tested, it doesn't ship
- **API Stability**: Clear versioning and migration guides for breaking changes

### 4. Community Ownership

Lumina is designed to be a shared resource for the ecosystem, not a single team's project. We've structured it for long-term sustainability and eventual foundation stewardship:

- Clear module boundaries enable independent contributions
- All decisions documented in commit history
- MIT/Apache-2.0 dual license (matching the ecosystem norm)
- Dependency choices favor established ecosystem standards (wgpu, taffy, cosmic-text, AccessKit)
- No proprietary dependencies, no single point of failure

### 5. Accessibility is Non-Negotiable

Accessibility isn't a checkbox. It's not Phase 47. It's built into the architecture from day one:
- AccessKit integration on desktop (Windows, macOS, Linux)
- ARIA bridge on web with semantic HTML generation
- Screen reader tested with NVDA, VoiceOver, Orca
- Controller-friendly patterns for Steam Deck and gamepad users

If it's not accessible, it's not done.

## Pre-Release Status

**Lumina is pre-1.0 software. Breaking API changes are expected and encouraged.**

Do not prioritize backward compatibility over getting the API right. The goal is to arrive at a clean, well-designed API by 1.0—not to preserve mistakes made along the way.

### What This Means in Practice

- **Breaking changes are free.** If an API is wrong, fix it. Don't add compatibility shims, deprecation layers, or "v2" variants. Just change it.
- **The only migration cost is updating examples.** The `examples/` directory is the only "downstream" code. When you change an API, update the examples to match.
- **Prefer correct over compatible.** If you discover a better design, implement it. Don't keep a worse API because it's what exists.
- **No backward-compatibility hacks.** No `_deprecated` suffixes, no re-exports of old names, no `#[deprecated]` attributes pointing to new APIs. Clean breaks only.

### When We'll Care About Compatibility

After 1.0, we'll follow semver strictly. But until then, the entire API surface is malleable. Use this freedom to make Lumina's API as good as it can be.

## Target Platforms (Priority Order)

1. **Linux/SteamOS (Vulkan)** - Primary target
2. Windows (DX12/Vulkan)
3. macOS (Metal)
4. Web (WebGPU/WebGL2)
5. iOS (Metal) - Planned
6. Android (Vulkan) - Planned
7. RISC-V Linux (Vulkan/GL) - Experimental, see `docs/RISC_V_SUPPORT.md`

## Architecture

### Module Overview

| Module | Purpose | Key Types |
|--------|---------|-----------|
| `a11y/` | Accessibility via AccessKit and ARIA | `AccessibilityAttrs`, `Role`, `AccessibilityTreeBuilder`, `WebAccessibilityBridge` |
| `api/` | Public user-facing API | `View`, `Style`, `Color`, `Position`, `Signal`, `Effect`, `Computed`, `DisplayConfig`, `Shortcut`, `ShortcutRegistry`, `DragDropHandler`, `PointerEvent`, `KeyEvent`, `ScrollEvent`, `EventResult`, `EventHandlers` |
| `backend/` | WGPU GPU management | `Renderer`, `SdfPipeline`, `QuadInstance`, `HeadlessContext`, `WebContext` |
| `compositor/` | Render graph orchestration | `Compositor` |
| `engine/` | High-refresh loop logic | `Engine` |
| `layout/` | Taffy layout integration | `Layout`, `ViewTree` (with event dispatch) |
| `math/` | Pure, testable logic | `Spring`, `Spring1D`, `spring_step`, `calculate_gaussian_weights` |
| `platform/desktop/` | Desktop integration (desktop feature) | `FileDialog`, `SystemTray`, `AppMenuBar`, `Clipboard`, `ClipboardImage` |
| `testing/` | Test utilities (cfg(test)) | `GoldenTest`, `HeadlessTestHarness` |
| `text/` | Cosmic-text integration | `TextRenderer`, `TextTransform` |
| `web/` | WASM/Browser integration (wasm32 only) | `LuminaApp`, `NumberSignal`, `StringSignal`, `BoolSignal`, `WebAccessibilityBridge` |

### Design Patterns

1. **Retained Mode View Graph**: Users declare UI structure; Lumina handles efficient updates
2. **Decoupled Loops**: Simulation (240Hz) and rendering (display refresh) run independently
3. **State Interpolation**: Smooth animations by interpolating between simulation ticks
4. **Instance Batching**: Single draw calls for thousands of shapes
5. **Logical Coordinates**: All user-facing coordinates are in logical pixels; HiDPI scaling is automatic

### HiDPI Support

Lumina supports HiDPI/Retina displays transparently. All user-facing coordinates are in **logical pixels** (e.g., `padding = 24.0` means 24 logical pixels regardless of display density). The compositor and text renderer handle scaling internally.

**Setup (once, during window creation):**
```rust
let scale_factor = window.scale_factor() as f32;
compositor.set_scale_factor(scale_factor);
text_renderer.set_scale_factor(scale_factor);
```

**Layout (use logical coordinates):**
```rust
// No manual division by scale factor!
let (w, h) = compositor.logical_size();
let padding = 24.0;
let content_width = w - padding * 2.0;
```

**Mouse events (convert to logical):**
```rust
let (mx, my) = compositor.to_logical(physical_x, physical_y);
```

**Rendering (automatic scaling):**
```rust
// QuadInstance and TextInstance use logical coordinates
// Compositor scales to physical pixels internally
compositor.render(&mut encoder, ..., &quads, ...);
compositor.render_text(&mut encoder, ..., &text_instances);
```

### Shader Architecture

- All shapes use Signed Distance Fields (SDFs)
- Single unit quad (2 triangles) instanced for all rendering
- Shadows computed analytically in shader (no geometry)
- Shaders located in `src/backend/shaders/`

#### Extended SDF Pipeline (sdf.wgsl)

The shader supports stylized rendering beyond clean rectangles:

**Vertex Shader:**
- Affine transforms (skew/shear + rotation) applied around quad center
- Shadow expansion for proper bounding
- Pre-transform local coords passed for SDF calculation

**Fragment Shader Stages:**
1. **Distortion** - FBM noise offsets UV coords for wobbly/hand-painted edges
2. **Shadow Pass** - Offset SDF with soft falloff
3. **Main Shape SDF** - Per-corner radii, anti-aliased edges
4. **Uber Material** - Texture/color blending with grunge alpha masking
5. **Border Pass** - Inner SDF for border rendering
6. **Composite** - Final shadow + shape mixing

**Performance:** All stages use branchless `mix()`/`step()` patterns for GPU efficiency.

### Event Handling

Views can register event handlers for interactive behavior. Handlers return `EventResult` to control propagation and pointer capture.

**Basic click handling:**
```rust
View::new()
    .on_click(|e| {
        println!("Clicked at ({}, {})", e.x, e.y);
        EventResult::Consume
    })
```

**Drag operations with pointer capture:**
```rust
let dragging = Signal::new(false);
View::new()
    .on_pointer_down({
        let dragging = dragging.clone();
        move |_| {
            dragging.set(true);
            EventResult::ConsumeAndCapture  // Capture pointer
        }
    })
    .on_pointer_move({
        let dragging = dragging.clone();
        move |e| {
            if dragging.get() {
                // Update value based on drag
            }
            EventResult::Consume
        }
    })
    .on_pointer_up({
        let dragging = dragging.clone();
        move |_| {
            dragging.set(false);
            EventResult::Release  // Release capture
        }
    })
```

**Event dispatch via ViewTree:**
```rust
// In your event loop
match event {
    MouseDown { x, y, button } => {
        let event = PointerEvent::new(x, y).with_button(button);
        view_tree.handle_pointer_event(event, PointerEventKind::Down);
    }
    MouseUp { x, y, button } => {
        let event = PointerEvent::new(x, y).with_button(button);
        view_tree.handle_pointer_event(event, PointerEventKind::Up);
    }
    MouseMove { x, y } => {
        let event = PointerEvent::new(x, y);
        view_tree.handle_pointer_event(event, PointerEventKind::Move);
    }
    Scroll { x, y, delta_x, delta_y } => {
        let event = ScrollEvent::new(x, y, delta_x, delta_y);
        view_tree.handle_scroll_event(event);
    }
    KeyDown { key, modifiers } => {
        let event = KeyEvent::down(key, modifiers);
        view_tree.handle_key_event(event);
    }
}
```

**Available handlers:**
| Handler | Fires when | Notes |
|---------|-----------|-------|
| `on_click` | Pointer down+up on same view | Receives click count for double-click |
| `on_double_click` | `click_count >= 2` | Convenience for double-click handling |
| `on_context_menu` | Right-click or Ctrl+click (macOS) | Position included for menu placement |
| `on_pointer_down` | Pointer button pressed | Return `ConsumeAndCapture` for drag |
| `on_pointer_up` | Pointer button released | Return `Release` to release capture |
| `on_pointer_move` | Pointer moves | Receives events even outside bounds when captured |
| `on_mouse_enter` | Pointer enters view bounds | Position is entry point |
| `on_mouse_leave` | Pointer exits view bounds | Position is exit point |
| `on_scroll` | Scroll wheel/trackpad | Includes delta and precision info |
| `on_focus` | View gains keyboard focus | |
| `on_blur` | View loses keyboard focus | |
| `on_key_down` | Key pressed (when focused) | |
| `on_key_up` | Key released (when focused) | |

**EventResult variants:**
- `Propagate`: Not handled, allow other handlers
- `Consume`: Handled, stop propagation
- `ConsumeAndCapture`: Handled + capture all future pointer events
- `Release`: Release pointer capture

## Development Guidelines

### Code Standards

1. **No unsafe in public API** - The `#![deny(unsafe_code)]` attribute enforces this
2. **Testable math** - All pure logic in `math/` module, tested without GPU
3. **Minimal dependencies** - Prefer standard library; justify each dependency
4. **Document public items** - `#![warn(missing_docs)]` is enabled
5. **No unused code** - Never leave unused fields, variables, or functions. If adding infrastructure for future use, ensure it's immediately usable (add getter methods, etc.) so the code is actually exercised
6. **No shortcuts** - If something feels hacky, it probably is. Take the time to do it right.

### The Quality Test

Before considering any feature complete, ask: "Would this hold up next to the best UI work in the industry?" This means applying real scrutiny to:

- Visual polish (anti-aliasing, animation smoothness, color accuracy)
- Performance (consistent frame times, efficient GPU usage)
- Developer experience (clear errors, intuitive APIs, good documentation)
- Accessibility (screen reader support, keyboard navigation, high contrast)

The Rust ecosystem has already proven it can match this bar—cosmic-text, wgpu, and AccessKit are world-class. We should hold ourselves to the same standard.

### Testing Strategy

- **Unit tests**: Pure logic in `math/` module
- **Integration tests**: In `tests/` directory
- **Golden tests**: GPU rendering compared to known-good images (Phase 5)
- **Headless testing**: Using wgpu software backend
- **Real hardware testing**: Not just CI—test on actual Linux machines, Steam Deck, etc.

### Performance Considerations

- Target: 10,000+ quads at 60fps baseline
- Use instance batching, avoid per-shape draw calls
- Downsample before blur operations
- Implement damage tracking for partial redraws
- Zero allocations in the hot render path

## Current Implementation Status

### Phase 1: Visual Core (COMPLETE)
- [x] Project structure and module scaffolding
- [x] API types (View, Style, Color, TextureId) - `src/api/`
- [x] Buffer definitions (QuadVertex, QuadInstance) - `src/backend/buffers.rs`
- [x] SDF shader with shadows and borders - `src/backend/shaders/sdf.wgsl`
- [x] SDF pipeline with uniform buffer and bind groups - `src/backend/pipelines/sdf.rs`
- [x] Renderer with surface management - `src/backend/renderer.rs`
- [x] **Stylized Rendering Pipeline:**
  - [x] QuadInstance extended with `transform_style` and `texture_params`
  - [x] Affine transforms (skew/rotation) in vertex shader
  - [x] Uber-material system (texture + color blending)
  - [x] SDF distortion via FBM noise for wobbly edges
  - [x] Grunge texture masking support
  - [x] TextureManager for PNG/RGBA texture loading - `src/backend/textures.rs`
- [x] WGPU surface integration with winit
- [x] Instance buffer management (dynamic growth)
- [x] Render loop implementation
- [x] Verification: 10,000 animated quads at 60fps - `examples/benchmark.rs`

### Phase 2: Compositor (COMPLETE)
- [x] Gaussian blur weight calculation - `src/math/blur.rs` (4 tests)
- [x] Render target manager - `src/backend/render_targets.rs` (2 tests)
- [x] Blur shader with separable Gaussian - `src/backend/shaders/blur.wgsl`
- [x] Blit/composite shader - `src/backend/shaders/blit.wgsl`
- [x] Blur pipeline with ping-pong passes - `src/backend/pipelines/blur.rs`
- [x] Blit pipeline for copy/composite - `src/backend/pipelines/blit.rs`
- [x] Compositor multi-pass rendering - `src/compositor/mod.rs`
- [x] Backdrop blur demo example - `examples/backdrop_demo.rs`

### Phase 3: Text & Layout (COMPLETE)
- [x] Layout struct wrapping Taffy - `src/layout/mod.rs`
- [x] TextRenderer with glyph rasterization - `src/text/mod.rs`
- [x] GlyphAtlas with shelf-based bin packing - `src/text/atlas.rs`
- [x] TextInstance buffer for glyph quads - `src/backend/buffers.rs`
- [x] TextPipeline for text rendering - `src/backend/pipelines/text.rs`
- [x] Text shader for atlas sampling - `src/backend/shaders/text.wgsl`
- [x] Compositor text rendering integration - `src/compositor/mod.rs`
- [x] Text demo example - `examples/text_demo.rs`
- [x] Layout properties in Style (width, height, flex, gap, etc.) - `src/api/style.rs`
- [x] ViewTree with View-to-Taffy synchronization - `src/layout/mod.rs`
- [x] Layout demo example - `examples/layout_demo.rs`

### Phase 4: Developer API (COMPLETE)
- [x] View struct with fluent API - `src/api/view.rs`
- [x] Style builder - `src/api/style.rs`
- [x] Spring physics - `src/math/spring.rs` (9 tests)
- [x] State management (signals/observers) - `src/api/state.rs` (10 tests)
  - [x] `Signal<T>` - Reactive value with automatic dependency tracking
  - [x] `Effect` - Side effects that re-run when dependencies change
  - [x] `Computed<T>` - Derived values computed from signals
  - [x] Helper functions: `effect()`, `memo()`, `batch()`

### Phase 5: Production Readiness (COMPLETE)
- [x] **Headless Testing Infrastructure:**
  - [x] GPU readback utility - `src/backend/readback.rs`
  - [x] Headless context with software backend - `src/backend/headless.rs`
  - [x] Golden image comparison - `src/testing/golden.rs`
  - [x] Test harness - `src/testing/harness.rs`
  - [x] Integration tests - `tests/headless_render.rs` (6 tests)
- [x] **AccessKit Integration:**
  - [x] Accessibility types (Role, Live, AccessibilityAttrs) - `src/a11y/node.rs` (3 tests)
  - [x] View struct extended with a11y field - `src/api/view.rs`
  - [x] Tree builder for AccessKit nodes - `src/a11y/tree.rs` (4 tests)
  - [x] Action conversion for AT requests - `src/a11y/tree.rs`

### Phase 6: High-Refresh Engine (COMPLETE)
- [x] **Decoupled Simulation:**
  - [x] Engine struct with configurable tick rate - `src/engine/mod.rs`
  - [x] update() returns tick count and interpolation alpha
  - [x] Helper methods: consume_tick(), interpolation_alpha(), reset()
- [x] **State Interpolation:**
  - [x] QuadState for interpolatable properties - `src/engine/interpolation.rs`
  - [x] InterpolatedQuad for prev/current state tracking
  - [x] InterpolatedState collection for managing scene - `src/engine/interpolation.rs` (4 tests)
  - [x] Smooth position, size, opacity, rotation interpolation
- [x] **Mailbox Presentation:**
  - [x] PresentationMode enum (Vsync, Mailbox, Immediate, FifoRelaxed) - `src/backend/renderer.rs`
  - [x] Renderer::with_presentation_mode() constructor
  - [x] set_presentation_mode() for runtime changes
  - [x] Automatic fallback to best available mode
- [x] **Damage Tracking:**
  - [x] DamageRegion with union/intersection/clamp - `src/engine/damage.rs` (7 tests)
  - [x] DamageTracker for dirty rect collection
  - [x] compute_scissor_region() for GPU optimization
  - [x] Automatic full redraw when damage exceeds threshold
- [x] **Demo Example:**
  - [x] high_refresh_demo with 240Hz physics, interpolated rendering - `examples/high_refresh_demo.rs`

### Phase 8: WASM/Web Target (COMPLETE)
- [x] **8.1: WASM Dependencies:**
  - [x] Added `wasm-bindgen`, `wasm-bindgen-futures`, `js-sys` - `Cargo.toml`
  - [x] Added `web-sys` with required features (Window, Document, HtmlCanvasElement, etc.)
  - [x] Added `console_error_panic_hook` for better error messages
  - [x] Added `wasm-bindgen-test` for browser testing
  - [x] Added `wasm` and `webgl` feature flags
  - [x] Verified: `cargo check --target wasm32-unknown-unknown` succeeds
- [x] **8.2: WASM Backend (WebContext):**
  - [x] `WebContext` struct with canvas/device/queue/surface - `src/backend/web.rs`
  - [x] `WebError` enum with thiserror - `src/backend/web.rs`
  - [x] Conditional exports in `src/backend/mod.rs`
  - [x] Re-exports from crate root (`WebContext`, `WebError`)
  - [x] HiDPI support (device_pixel_ratio, to_logical, to_physical)
  - [x] 6 WASM tests (wasm-bindgen-test)
- [x] **8.3: JS Bridge (COMPLETE):**
  - [x] `LuminaApp` struct exposed to JavaScript - `src/web/bridge.rs`
  - [x] `NumberSignal`, `StringSignal`, `BoolSignal` wrappers
  - [x] Signal registration methods
  - [x] Resize handling, FPS tracking, HiDPI support
  - [x] Render methods: `render_clear()`, `render_rect()`, `render_styled_rect()`
  - [x] Animation helpers: `request_animation_frame()`, `cancel_animation_frame()`, `now()`
  - [x] Time tracking: `advance_time()`, `time()`
  - [x] 14 WASM tests (signals, timing, animation, dimensions)
- [x] **8.4: Browser Accessibility (COMPLETE):**
  - [x] `WebAccessibilityBridge` for ARIA attributes - `src/a11y/web.rs`
  - [x] `role_to_aria_string()` and `live_to_aria_string()` mapping functions
  - [x] Visually-hidden DOM node management for screen readers
  - [x] Full ARIA attribute support (label, description, states, values)
  - [x] Semantic HTML elements for better baseline accessibility
  - [x] Focusable element tabindex management
  - [x] 22 WASM tests for accessibility bridge
- [x] **8.5: Web Demo Example (COMPLETE):**
  - [x] Standalone crate with trunk build - `examples/web_demo/`
  - [x] Animated demo with orbiting cards and pulsing center
  - [x] HTML shell with loading indicator - `examples/web_demo/index.html`
  - [x] CSS with HiDPI and accessibility support - `examples/web_demo/style.css`
  - [x] Trunk configuration - `examples/web_demo/Trunk.toml`
- [x] **8.6: TypeScript Definitions (COMPLETE):**
  - [x] Complete type definitions - `examples/web_demo/lumina.d.ts`
  - [x] LuminaApp, Signal types, accessibility types
  - [x] Note about wasm-pack auto-generation for production
- [x] **8.7: Framework Integration Docs (COMPLETE):**
  - [x] React integration guide with hooks - `docs/WEB_INTEGRATION.md`
  - [x] Vue 3 Composition and Options API examples
  - [x] Svelte 4 and Svelte 5 (Runes) examples
  - [x] Vanilla JavaScript example
  - [x] Accessibility, performance tips, troubleshooting

### Phase 9: Platform Integration (COMPLETE)
- [x] **9.1: Platform Dependencies:**
  - [x] Added `drm` (0.14), `drm-fourcc` (2.2), `evdev` (0.13), `gbm` (0.18), `nix` (0.29) - `Cargo.toml`
  - [x] Feature flags: `platform-drm`, `platform-gbm`, `embedded`
  - [x] Linux-only conditional compilation
- [x] **9.2: Platform Module Structure:**
  - [x] `src/platform/mod.rs` - Platform abstraction and exports
  - [x] `src/platform/drm/mod.rs` - DRM module
  - [x] `src/platform/input/mod.rs` - Input module
- [x] **9.3: DRM Device Enumeration:**
  - [x] `DrmDevice` with `open()`, `open_default()`, `connectors()` - `src/platform/drm/device.rs`
  - [x] `DrmError` with descriptive variants including permission hints
  - [x] `ConnectorInfo`, `ModeInfo`, `ConnectorType` types
  - [x] 8 unit tests
- [x] **9.4: Modesetting:**
  - [x] `DisplayConfig` for CRTC/connector binding - `src/platform/drm/modesetting.rs`
  - [x] `set_framebuffer()`, `page_flip()`, `wait_vblank()`
  - [x] CRTC allocation algorithm
  - [x] 4 unit tests
- [x] **9.5: Framebuffer Management:**
  - [x] `DumbBuffer` for CPU rendering - `src/platform/drm/buffer.rs`
  - [x] Pixel operations: `clear()`, `set_pixel()`, `fill_rect()`
  - [x] ARGB8888 format support
  - [x] 6 unit tests
- [x] **9.6: GBM Buffer Integration:**
  - [x] `GbmBuffer` for zero-copy GPU rendering - `src/platform/drm/buffer.rs`
  - [x] Feature-gated behind `platform-gbm`
  - [x] Framebuffer creation from GBM buffer objects
- [x] **9.7: evdev Input Handling:**
  - [x] `InputProcessor` with device enumeration - `src/platform/input/evdev.rs`
  - [x] `InputEvent` enum (PointerMotion, KeyPress, Touch, etc.)
  - [x] Key and button code constants
  - [x] 10 unit tests
- [x] **9.8: Touchscreen Gesture Recognition:**
  - [x] `GestureRecognizer` - `src/platform/input/touch.rs`
  - [x] `TouchGesture` (Tap, LongPress, Swipe, Pan, Pinch, Rotate, TwoFingerTap)
  - [x] `TouchState` for multi-touch tracking
  - [x] 13 unit tests
- [x] **9.9: Mock Infrastructure:**
  - [x] `MockDrmDevice`, `MockConnector`, `MockMode` - `src/platform/drm/mock.rs`
  - [x] `MockInputDevice`, `MockInputProcessor` - `src/platform/input/mock.rs`
  - [x] Full mock coverage for CI testing without hardware
  - [x] 16 mock tests
- [x] **9.10: Demo Examples:**
  - [x] `kiosk_demo.rs` - DRM/KMS kiosk with input handling
  - [x] `compositor_demo.rs` - Window decoration rendering demo
- [x] **9.11: Integration Tests:**
  - [x] `tests/platform_linux.rs` - 57 tests total (exceeds 40+ target)
  - [x] Real hardware tests marked `#[ignore]`

### Phase 10: Desktop Integration (COMPLETE)
- [x] **10.1: Keyboard Shortcut System:**
  - [x] `Shortcut` with platform-aware Ctrl→Cmd mapping - `src/api/shortcuts.rs`
  - [x] `ShortcutRegistry<T>` for action mapping - `src/api/shortcuts.rs`
  - [x] `Modifier` enum (Primary, Shift, Alt, Ctrl, Cmd)
  - [x] `Key` enum covering full keyboard
  - [x] Common shortcuts: save(), open(), copy(), paste(), undo(), redo()
  - [x] Platform-aware display strings (⌘ on macOS, Ctrl+ on others)
  - [x] 30 unit tests
- [x] **10.2: Drag & Drop Support:**
  - [x] `DragDropHandler` state machine - `src/api/drag_drop.rs`
  - [x] `DragState` enum (None, Hovering, Dropped)
  - [x] Extension filtering with `accept_extensions()`
  - [x] Custom filter predicates
  - [x] 23 unit tests
- [x] **10.3: Desktop Platform Module:**
  - [x] `src/platform/desktop/mod.rs` with cross-platform exports
  - [x] Feature-gated behind `desktop` feature
  - [x] Non-WASM conditional compilation
- [x] **10.4: Native File Dialogs:**
  - [x] `FileDialog` with open/save/directory methods - `src/platform/desktop/dialogs.rs`
  - [x] `FileDialogConfig` builder pattern
  - [x] `FileFilter` with presets (IMAGE, AUDIO, VIDEO, TEXT, ALL)
  - [x] Message dialogs: message(), error(), warning(), confirm(), yes_no()
  - [x] 16 unit tests
- [x] **10.5: System Tray Support:**
  - [x] `SystemTray` with icon and context menu - `src/platform/desktop/tray.rs`
  - [x] `TrayConfig` builder pattern
  - [x] `TrayMenuItem` and `TrayMenuEntry` types
  - [x] Event polling with poll()/wait()
  - [x] 13 unit tests
- [x] **10.6: Native Menu Bar:**
  - [x] `AppMenuBar` with submenus - `src/platform/desktop/menu.rs`
  - [x] `MenuItemDef` with shortcut support
  - [x] `SubmenuDef` builder pattern
  - [x] Standard menu presets: file_menu(), edit_menu(), view_menu(), help_menu()
  - [x] Platform-specific window attachment
  - [x] Shortcut to muda Accelerator conversion
  - [x] 18 unit tests
- [x] **10.7: Clipboard Support:**
  - [x] `Clipboard` for text and image operations - `src/platform/desktop/clipboard.rs`
  - [x] `ClipboardImage` with RGBA pixel data
  - [x] get_text(), set_text(), get_image(), set_image(), clear()
  - [x] 16 unit tests (3 ignored, require display server)
- [x] **10.8: Dependencies & Feature Flags:**
  - [x] Added `rfd` (0.15) for file dialogs
  - [x] Added `tray-icon` (0.19) for system tray
  - [x] Added `muda` (0.16) for native menus
  - [x] Added `arboard` (3.4) for clipboard
  - [x] `desktop` feature flag in Cargo.toml
  - [x] `full` feature combining desktop + platform-full
- [x] **10.9: Re-exports:**
  - [x] Shortcuts and drag/drop from crate root (always available)
  - [x] Desktop types from crate root (when `desktop` feature enabled)
  - [x] Platform module conditional compilation updated

## Key Files

| File | Purpose | Tests |
|------|---------|-------|
| `Cargo.toml` | Dependencies and feature flags | - |
| `src/lib.rs` | Crate root, public exports | - |
| `src/api/view.rs` | Core View abstraction with event handlers and `with_style()` API | - |
| `src/api/style.rs` | Style builder (transforms, materials, distortion) | - |
| `src/api/color.rs` | Color with HDR and sRGB support | - |
| `src/api/state.rs` | Reactive state: Signal, Effect, Computed, batch() | 16 tests |
| `src/api/display.rs` | HiDPI display configuration and coordinate conversion | 5 tests |
| `src/api/shortcuts.rs` | Platform-aware keyboard shortcuts (Ctrl→Cmd) | 30 tests |
| `src/api/drag_drop.rs` | Drag and drop file handling | 23 tests |
| `src/api/events.rs` | Event types: PointerEvent, KeyEvent, ScrollEvent, EventResult | 21 tests |
| `src/backend/renderer.rs` | WGPU device/queue initialization | - |
| `src/backend/buffers.rs` | QuadVertex and QuadInstance (extended attrs) | - |
| `src/backend/render_targets.rs` | Offscreen texture management for multi-pass | 2 tests |
| `src/backend/pipelines/sdf.rs` | SDF render pipeline | - |
| `src/backend/pipelines/blur.rs` | Separable Gaussian blur pipeline | - |
| `src/backend/pipelines/blit.rs` | Blit/copy/composite pipeline | - |
| `src/backend/pipelines/text.rs` | Text rendering pipeline | - |
| `src/backend/headless.rs` | Headless GPU context for testing | - |
| `src/backend/readback.rs` | GPU texture readback utility | - |
| `src/backend/textures.rs` | TextureManager for PNG/RGBA loading | 2 tests |
| `src/backend/web.rs` | WASM/Web context with canvas integration (wasm32 only) | 6 tests |
| `src/web/mod.rs` | Web module exports (wasm32 only) | - |
| `src/web/bridge.rs` | JS bridge: LuminaApp, Signal wrappers, render methods (wasm32 only) | 14 tests |
| `src/backend/shaders/sdf.wgsl` | SDF shader (transforms, uber-material, distortion) | - |
| `src/backend/shaders/blur.wgsl` | Separable Gaussian blur shader | - |
| `src/backend/shaders/blit.wgsl` | Full-screen blit/composite shader | - |
| `src/backend/shaders/text.wgsl` | Glyph atlas text shader | - |
| `src/compositor/mod.rs` | Multi-pass compositor with backdrop blur effects + text | - |
| `src/a11y/mod.rs` | Accessibility module exports | - |
| `src/a11y/node.rs` | Accessibility types (Role, AccessibilityAttrs) | 3 tests |
| `src/a11y/tree.rs` | AccessKit tree builder and action handling | 4 tests |
| `src/a11y/web.rs` | Web accessibility bridge using ARIA (wasm32 only) | 22 tests |
| `src/platform/mod.rs` | Platform integration exports (Linux DRM/KMS only) | - |
| `src/platform/drm/mod.rs` | DRM module exports | - |
| `src/platform/drm/device.rs` | DRM device enumeration and opening | 8 tests |
| `src/platform/drm/modesetting.rs` | KMS display configuration | 4 tests |
| `src/platform/drm/buffer.rs` | DumbBuffer and GbmBuffer framebuffer management | 6 tests |
| `src/platform/drm/mock.rs` | Mock DRM types for CI testing | 16 tests |
| `src/platform/input/mod.rs` | Input module exports | - |
| `src/platform/input/evdev.rs` | evdev input device handling | 10 tests |
| `src/platform/input/touch.rs` | Touchscreen gesture recognition | 13 tests |
| `src/platform/input/mock.rs` | Mock input types for CI testing | - |
| `src/platform/desktop/mod.rs` | Desktop integration exports (non-WASM, desktop feature) | - |
| `src/platform/desktop/dialogs.rs` | Native file dialogs via rfd | 16 tests |
| `src/platform/desktop/tray.rs` | System tray icon and menu | 13 tests |
| `src/platform/desktop/menu.rs` | Native application menu bar | 18 tests |
| `src/platform/desktop/clipboard.rs` | Clipboard text and image operations | 17 tests |
| `src/testing/mod.rs` | Test utilities module exports | - |
| `src/testing/golden.rs` | Golden image comparison | 2 tests |
| `src/testing/harness.rs` | Headless test harness | - |
| `src/text/atlas.rs` | Glyph atlas with shelf bin packing, usage tracking | 4 tests |
| `src/math/blur.rs` | Gaussian weight calculation | 4 tests |
| `src/math/spring.rs` | Spring physics for animations (1D and 2D) | 9 tests |
| `src/engine/mod.rs` | Decoupled simulation/render engine | 4 tests |
| `src/engine/interpolation.rs` | State interpolation for smooth rendering | 4 tests |
| `src/engine/damage.rs` | Dirty rect tracking for efficient redraws | 7 tests |
| `src/layout/mod.rs` | Taffy layout integration with event dispatch | - |
| `src/text/mod.rs` | Cosmic-text integration, TextTransform | 10 tests |
| `tests/headless_render.rs` | Headless GPU golden image tests | 6 tests |
| `tests/platform_linux.rs` | DRM/KMS and evdev platform integration tests (Linux only) | 57 tests |
| `examples/benchmark.rs` | 10k quad stress test | - |
| `examples/hello_sdf.rs` | Basic SDF rendering demo | - |
| `examples/backdrop_demo.rs` | Multi-pass backdrop blur effect demo | - |
| `examples/text_demo.rs` | Text rendering demo with glyph atlas | - |
| `examples/text_transform_demo.rs` | Italic, scale, rotation text transforms | - |
| `examples/layout_demo.rs` | Flexbox layout demo with ViewTree | - |
| `examples/state_demo.rs` | Reactive state management demo (terminal) | - |
| `examples/state_ui_demo.rs` | Reactive state with live GPU rendering | - |
| `examples/high_refresh_demo.rs` | 240Hz physics with interpolated 120fps+ rendering | - |
| `examples/app_demo.rs` | Complete task manager app demonstrating HiDPI API | - |
| `examples/kiosk_demo.rs` | DRM/KMS kiosk mode with input handling (Linux only) | - |
| `examples/compositor_demo.rs` | Window decoration rendering demo | - |
| `examples/web_demo/` | WASM web demo with trunk build | - |
| `examples/web_demo/lumina.d.ts` | TypeScript type definitions | - |
| `docs/MASTER_IMPLEMENTATION_PLAN.md` | Detailed roadmap (Phases 7-13) | - |
| `docs/PERFORMANCE_OPTIMIZATION_PLAN.md` | 6-phase performance optimization plan (P1-P6) | - |
| `docs/WEB_INTEGRATION.md` | React/Vue/Svelte integration guide | - |
| `docs/RISC_V_SUPPORT.md` | RISC-V platform support plan | - |
| `docs/user_stories.md` | User personas (Sarah, Marcus, Elias, Alex, Ravi) | - |

### Style Properties Reference

| Property | Type | Description |
|----------|------|-------------|
| `position` | `Position` | `Relative` (default) or `Absolute` positioning mode |
| `inset_top` | `Option<f32>` | Distance from top edge (for positioned elements) |
| `inset_right` | `Option<f32>` | Distance from right edge (for positioned elements) |
| `inset_bottom` | `Option<f32>` | Distance from bottom edge (for positioned elements) |
| `inset_left` | `Option<f32>` | Distance from left edge (for positioned elements) |
| `skew_x` | `f32` | Horizontal shear factor |
| `rotation` | `f32` | Rotation in radians |
| `texture` | `TextureId` | Material texture reference |
| `texture_mix` | `f32` | Color/texture blend (0.0-1.0) |
| `texture_scale` | `[f32; 2]` | Texture tiling scale |
| `distortion` | `f32` | SDF wobble strength |

### QuadInstance Layout (128 bytes)

| Offset | Field | Format |
|--------|-------|--------|
| 0 | position | Float32x2 |
| 8 | size | Float32x2 |
| 16 | color | Float32x4 |
| 32 | radii | Float32x4 |
| 48 | border_width | Float32 |
| 52 | border_color | Float32x4 |
| 68 | shadow_softness | Float32 |
| 72 | shadow_color | Float32x4 |
| 88 | shadow_offset | Float32x2 |
| 96 | transform_style | Float32x4 (skew_x, rotation, texture_mix, distortion) |
| 112 | texture_params | Float32x4 (texture_id, tile_x, tile_y, reserved) |

### TextInstance Layout (80 bytes)

| Offset | Field | Format |
|--------|-------|--------|
| 0 | position | Float32x2 |
| 8 | size | Float32x2 |
| 16 | uv | Float32x4 (u0, v0, u1, v1) |
| 32 | color | Float32x4 |
| 48 | transform | Float32x4 (skew_x, rotation, scale_x, scale_y) |
| 64 | origin | Float32x4 (offset_x, offset_y, reserved, reserved) |

## Dependency Rationale

Every dependency must justify its existence. We choose ecosystem standards where possible:

| Crate | Version | Why |
|-------|---------|-----|
| `wgpu` | 27.0.1 | Industry standard portable GPU API—the only serious choice |
| `winit` | 0.30.12 | Standard cross-platform windowing, used by the entire ecosystem |
| `glam` | 0.30.9 | SIMD-optimized math, Bevy ecosystem standard |
| `taffy` | 0.9.2 | Pure Rust Flexbox/Grid, used by Bevy and Dioxus |
| `cosmic-text` | 0.15.0 | Best-in-class text shaping, from System76 (powers COSMIC desktop) |
| `accesskit` | 0.21.1 | The standard for Rust accessibility |
| `bytemuck` | 1.24.0 | Zero-cost GPU buffer casting, universally used |
| `image` | 0.25.9 | PNG decoding for texture loading (PNG feature only) |
| `rfd` | 0.16.0 | Native file dialogs (desktop feature, optional) |
| `tray-icon` | 0.21.2 | System tray icons (desktop feature, optional, from Tauri) |
| `muda` | 0.17.1 | Native menu bars (desktop feature, optional, from Tauri) |
| `arboard` | 3.6.1 | Cross-platform clipboard (desktop feature, optional) |

**No C dependencies in the core. No cmake. No pkg-config nightmares.**

## Common Tasks

### Adding a new pipeline
1. Create new file in `src/backend/pipelines/`
2. Add shader in `src/backend/shaders/`
3. Export from `src/backend/pipelines/mod.rs`

### Adding a new math utility
1. Add to `src/math/`
2. Include unit tests in same file
3. Export from `src/math/mod.rs`

### Modifying the public API
1. Update types in `src/api/`
2. Update exports in `src/lib.rs`
3. Update this CLAUDE.md file
4. Update README.md examples if needed

## Documentation Sync Checklist

When making significant changes, update:
- [ ] This file (CLAUDE.md)
- [ ] README.md - **ALWAYS keep in sync with CLAUDE.md**:
  - Roadmap status table must match actual phase completion
  - Feature list must reflect current capabilities
  - Examples must work with current API
- [ ] docs/MASTER_IMPLEMENTATION_PLAN.md (if roadmap changes)
- [ ] Module-level doc comments
- [ ] CHANGELOG.md (when created)

**README/CLAUDE.md Sync Rule**: When updating implementation status in CLAUDE.md,
always update the README.md roadmap table to match. The README is the public face
of the project and must accurately reflect current status.

---

## Remember

We're building on the work of many others—wgpu, cosmic-text, taffy, AccessKit, and the broader Rust ecosystem. We're also building *for* others—the framework authors and application developers who could benefit from solid rendering infrastructure.

When in doubt, choose quality. When facing a shortcut, take the long way. When something feels "good enough," ask if we can make it excellent.

This is infrastructure meant to be shared. The extra effort compounds—not just for us, but for everyone who builds on top of it.
