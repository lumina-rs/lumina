# Claude Code Context for Lumina

This file provides context for AI assistants working on the Lumina project. Keep this file updated as the project evolves.

## Project Overview

**Lumina** is a high-performance, pure Rust UI compositor targeting 120fps+ rendering. It's designed to be a foundational library that other UI frameworks can build upon, capable of handling complex visual effects like blurs, shadows, and layered compositing.

### Core Mission
- Provide a type-safe, memory-safe UI rendering foundation
- Enable "write once, run everywhere" for Desktop, Web, and Game Engine overlays
- Future-proof architecture using SDFs for ray tracing compatibility

### Project Philosophy: Dependable UI Infrastructure

**Lumina's goal is to be fully secure, safe software that people can depend on.**

UI should not be a development concern—it should "just work." Developers using Lumina should focus their attention on higher-level app development, confident that the UI layer is reliable, predictable, and correct.

**Core Principles:**
1. **Memory Safety by Default**: Pure Rust with `#![deny(unsafe_code)]` in public API
2. **Predictable Behavior**: Every operation succeeds or returns a clear, actionable error
3. **Exhaustive Testing**: 100% test coverage target—if it's not tested, it doesn't ship
4. **API Stability**: Clear versioning and migration guides for breaking changes
5. **Platform Consistency**: Same behavior across Desktop, Web, Game Engine, and Embedded

When implementing features, choose the more conservative, testable, and explicit approach. Lumina is infrastructure—reliability matters more than cleverness.

### Target Platforms (Priority Order)
1. Linux/SteamOS (Vulkan) - Primary target
2. Windows (DX12/Vulkan)
3. macOS (Metal)
4. Web (WebGPU/WebGL2)

## Architecture

### Module Overview

| Module | Purpose | Key Types |
|--------|---------|-----------|
| `a11y/` | Accessibility via AccessKit and ARIA | `AccessibilityAttrs`, `Role`, `AccessibilityTreeBuilder`, `WebAccessibilityBridge` |
| `api/` | Public user-facing API | `View`, `Style`, `Color`, `Signal`, `Effect`, `Computed`, `DisplayConfig` |
| `backend/` | WGPU GPU management | `Renderer`, `SdfPipeline`, `QuadInstance`, `HeadlessContext`, `WebContext` |
| `compositor/` | Render graph orchestration | `Compositor` |
| `engine/` | High-refresh loop logic | `Engine` |
| `layout/` | Taffy layout integration | `Layout` |
| `math/` | Pure, testable logic | `Spring`, `Spring1D`, `spring_step`, `calculate_gaussian_weights` |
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
compositor.render_simple(&mut encoder, ..., &quads, ...);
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

## Development Guidelines

### Code Standards

1. **No unsafe in public API** - The `#![deny(unsafe_code)]` attribute enforces this
2. **Testable math** - All pure logic in `math/` module, tested without GPU
3. **Minimal dependencies** - Prefer standard library; justify each dependency
4. **Document public items** - `#![warn(missing_docs)]` is enabled
5. **No unused code** - Never leave unused fields, variables, or functions. If adding infrastructure for future use, ensure it's immediately usable (add getter methods, etc.) so the code is actually exercised

### Testing Strategy

- **Unit tests**: Pure logic in `math/` module
- **Integration tests**: In `tests/` directory
- **Golden tests**: GPU rendering compared to known-good images (Phase 5)
- **Headless testing**: Using wgpu software backend

### Performance Considerations

- Target: 10,000+ quads at 60fps baseline
- Use instance batching, avoid per-shape draw calls
- Downsample before blur operations
- Implement damage tracking for partial redraws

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
- [x] Glass demo example - `examples/glass_demo.rs`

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

## Key Files

| File | Purpose | Tests |
|------|---------|-------|
| `Cargo.toml` | Dependencies and feature flags | - |
| `src/lib.rs` | Crate root, public exports | - |
| `src/api/view.rs` | Core View abstraction with `with_style()` closure API | - |
| `src/api/style.rs` | Style builder (transforms, materials, distortion) | - |
| `src/api/color.rs` | Color with HDR and sRGB support | - |
| `src/api/state.rs` | Reactive state: Signal, Effect, Computed, batch() | 16 tests |
| `src/api/display.rs` | HiDPI display configuration and coordinate conversion | 5 tests |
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
| `src/compositor/mod.rs` | Multi-pass compositor with glass effects + text | - |
| `src/a11y/mod.rs` | Accessibility module exports | - |
| `src/a11y/node.rs` | Accessibility types (Role, AccessibilityAttrs) | 3 tests |
| `src/a11y/tree.rs` | AccessKit tree builder and action handling | 4 tests |
| `src/a11y/web.rs` | Web accessibility bridge using ARIA (wasm32 only) | 22 tests |
| `src/testing/mod.rs` | Test utilities module exports | - |
| `src/testing/golden.rs` | Golden image comparison | 2 tests |
| `src/testing/harness.rs` | Headless test harness | - |
| `src/text/atlas.rs` | Glyph atlas with shelf bin packing, usage tracking | 4 tests |
| `src/math/blur.rs` | Gaussian weight calculation | 4 tests |
| `src/math/spring.rs` | Spring physics for animations (1D and 2D) | 9 tests |
| `src/engine/mod.rs` | Decoupled simulation/render engine | 4 tests |
| `src/engine/interpolation.rs` | State interpolation for smooth rendering | 4 tests |
| `src/engine/damage.rs` | Dirty rect tracking for efficient redraws | 7 tests |
| `src/layout/mod.rs` | Taffy layout integration | - |
| `src/text/mod.rs` | Cosmic-text integration, TextTransform | 10 tests |
| `tests/headless_render.rs` | Headless GPU golden image tests | 6 tests |
| `examples/benchmark.rs` | 10k quad stress test | - |
| `examples/hello_glass.rs` | Basic SDF rendering demo | - |
| `examples/glass_demo.rs` | Multi-pass blur/glass effect demo | - |
| `examples/text_demo.rs` | Text rendering demo with glyph atlas | - |
| `examples/text_transform_demo.rs` | Italic, scale, rotation text transforms | - |
| `examples/layout_demo.rs` | Flexbox layout demo with ViewTree | - |
| `examples/state_demo.rs` | Reactive state management demo (terminal) | - |
| `examples/state_ui_demo.rs` | Reactive state with live GPU rendering | - |
| `examples/high_refresh_demo.rs` | 240Hz physics with interpolated 120fps+ rendering | - |
| `examples/app_demo.rs` | Complete task manager app demonstrating HiDPI API | - |
| `examples/web_demo/` | WASM web demo with trunk build | - |
| `examples/web_demo/lumina.d.ts` | TypeScript type definitions | - |
| `docs/MASTER_IMPLEMENTATION_PLAN.md` | Detailed roadmap (Phases 7-13) | - |
| `docs/WEB_INTEGRATION.md` | React/Vue/Svelte integration guide | - |

### Style Properties Reference

| Property | Type | Description |
|----------|------|-------------|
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

| Crate | Version | Why |
|-------|---------|-----|
| `wgpu` | 27 | Industry standard portable GPU API |
| `winit` | 0.30 | Standard cross-platform windowing |
| `glam` | 0.30 | SIMD-optimized math, Bevy ecosystem standard |
| `taffy` | 0.9 | Pure Rust Flexbox/Grid, used by Bevy |
| `cosmic-text` | 0.15 | Best-in-class text shaping, from System76 |
| `accesskit` | 0.21 | OS accessibility integration |
| `bytemuck` | 1.24 | Zero-cost GPU buffer casting |
| `image` | 0.25 | PNG decoding for texture loading (PNG only) |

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

## Governance

Lumina is designed for eventual foundation stewardship:
- Clear module boundaries enable team ownership
- All decisions documented in commit history
- No proprietary dependencies
- MIT/Apache-2.0 dual license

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
