# Implementation Plan: Project Lumina

**The High-Fidelity, Pure Rust UI Compositor for the Post-C++ Era**

## 1. Mission Statement

To create a type-safe, memory-safe, and highly performant UI rendering foundation for the future of computing.

* **Performance:** High-performance rendering targeting **120fps+** on 4K/High-DPI displays with complex visual effects (blur, shadows, compositing).
* **Durability:** Maximum test coverage via logic separation (math vs. render) and minimal external dependencies.
* **Portability:** Write once, run on Desktop (Vulkan/Metal/DX12), Web (WebGL2/WebGPU), and embedded Game Engines (Bevy/Godot overlays).
* **Future Proofing:** Built on Signed Distance Fields (SDFs) to ensure infinite resolution scaling and compatibility with future Ray Tracing pipelines.
* **Foundation Ready:** Modular architecture designed for eventual community/foundation stewardship with clear ownership boundaries.

---

## 2. The Tech Stack

We choose stability, standard compliance, and performance.

| Layer | Component | Crate | Version | Rationale |
| :--- | :--- | :--- | :--- | :--- |
| **GPU Core** | Renderer | `wgpu` | 27 | The standard for portable, safe graphics. WebGL2/WebGPU compatible. |
| **Windowing** | Shell | `winit` | 0.30 | Universal window handling. |
| **Math** | Algebra | `glam` | 0.30 | SIMD-optimized linear algebra; standard in Rust gamedev. |
| **Layout** | Flexbox/Grid | `taffy` | 0.9 | High-performance, pure Rust layout engine. |
| **Typography** | Text | `cosmic-text` | 0.15 | Native-quality shaping & fallback without system dependencies. |
| **Accessibility** | A11y | `accesskit` | 0.21 | Critical for OS-level screen reader integration. |
| **Utilities** | Safety | `bytemuck` | 1.24 | Zero-cost, safe data casting. |

**Minimum Supported Rust Version (MSRV):** 1.88 (Rust 2024 Edition)

---

## 3. Architecture Overview

The system relies on a **Retained Mode "View Graph"** that compiles down to a **Stateless Render List**. It decouples the **Simulation Loop** (Physics/Layout) from the **Render Loop** (Painting) to guarantee high refresh rates.

```mermaid
graph TD
    UserCode[User App Code] -->|Defines Views| ViewGraph[View Graph (Arena)]

    subgraph "Simulation Loop (Fixed Tick)"
    ViewGraph -->|1. Layout| Taffy[Taffy Layout Engine]
    ViewGraph -->|2. Physics| Animator[Spring Physics Integration]
    end

    subgraph "Render Loop (120Hz+)"
    Animator -->|3. Interpolate| RenderState[Interpolated State]
    RenderState -->|4. Diff & Cull| RenderGraph[Render Graph Builder]
    RenderGraph -->|5. Compile| CommandBuffer[WGPU Commands]
    end

    CommandBuffer --> GPU
```

---

## 4. Graphics Processing Pipeline

The SDF shader processes each quad instance through a multi-stage pipeline:

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                           VERTEX SHADER                                     │
│                                                                             │
│   Unit Quad ──▶ Shadow Expand ──▶ Affine Transform ──▶ NDC Projection      │
│   (2 tris)       (padding)        (skew + rotate)      (+ Y-flip)          │
│                                                                             │
└─────────────────────────────────────────────────────────────────────────────┘
                                       │
                                       ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│                          FRAGMENT SHADER                                    │
│                                                                             │
│   ┌─────────────┐   ┌─────────────┐   ┌─────────────┐   ┌─────────────┐   │
│   │ DISTORTION  │   │   SHADOW    │   │  MAIN SDF   │   │    UBER     │   │
│   │             │   │             │   │             │   │  MATERIAL   │   │
│   │ FBM noise   │──▶│ Offset +    │──▶│ Per-corner  │──▶│ Texture +   │   │
│   │ UV offset   │   │ soft edge   │   │ radii + AA  │   │ color mix   │   │
│   └─────────────┘   └─────────────┘   └─────────────┘   └──────┬──────┘   │
│                                                                 │          │
│                                                                 ▼          │
│                       ┌─────────────┐   ┌─────────────────────────────┐   │
│                       │   BORDER    │   │        COMPOSITE            │   │
│                       │             │──▶│                             │   │
│                       │ Inner SDF   │   │  shadow + shape ──▶ OUTPUT  │   │
│                       │ + mask      │   │                             │   │
│                       └─────────────┘   └─────────────────────────────┘   │
│                                                                             │
└─────────────────────────────────────────────────────────────────────────────┘
```

### Pipeline Stages Detail

| Stage | Purpose | Key Operations |
|-------|---------|----------------|
| **Distortion** | Wobbly/hand-painted edges | 3-octave FBM noise, UV offset |
| **Shadow** | Soft drop shadows | SDF offset, smoothstep falloff |
| **Main SDF** | Shape rendering | `sd_rounded_box`, per-corner radii, `fwidth` AA |
| **Uber Material** | Texture blending | Atlas sample, `mix()` by `texture_mix`, grunge alpha |
| **Border** | Border rendering | Inner SDF, border mask |
| **Composite** | Final output | Shadow + shape blending |

### Performance Characteristics

- **Branchless:** All stages use `mix()`/`step()` patterns
- **Single Draw Call:** Thousands of quads via instancing
- **Zero Overhead:** Quads with default values (no transform, no texture) have identity behavior

---

## 5. Phase-by-Phase Roadmap

### Phase 1: The Visual Core (SDF Renderer)

*Goal: Render a single rounded rectangle with shadows and borders using 0 geometry (only 2 triangles).*

- [x] **1.1. Scaffolding:** Initialize `wgpu` (Instance, Adapter, Device, Surface). *(Renderer struct in `backend/renderer.rs`)*
- [x] **1.2. The Quad Pipeline:**
    - Create a `QuadInstance` struct: `[pos, size, color, radii, border_width, softness]`. *(in `backend/buffers.rs`)*
    - Implement **Instance Batching**: A single vertex buffer (unit quad) + dynamic instance buffer. *(in `backend/pipelines/sdf.rs`)*
- [x] **1.3. The Shader (`sdf.wgsl`):**
    - Implement `sd_rounded_box` (Signed Distance Function).
    - Implement analytic anti-aliasing (`smoothstep`).
    - Implement pure-shader drop shadows (distance offsets) to avoid extra geometry.
- [x] **1.4. Stylized Rendering Pipeline:**
    - Extended `QuadInstance` with `transform_style` and `texture_params` fields.
    - **Vertex Shader:** Affine transforms (skew/shear + rotation) around quad center.
    - **Fragment Shader:** Uber-material system with texture/color blending.
    - **SDF Distortion:** FBM noise for wobbly/hand-painted edge effects.
    - **Grunge Masking:** Texture alpha modulates output for weathered aesthetics.
    - **Performance:** Branchless `mix()`/`step()` patterns throughout.
- [x] **1.5. Surface Integration:** Connect renderer to winit window surface. *(in `backend/renderer.rs`)*
- [x] **1.6. Verification:** Render 10,000 instanced quads at 60fps. *(in `examples/benchmark.rs`)*

### Phase 2: The Compositor (Blur & Effects)

*Goal: Enable real-time background blur and compositing effects.*

- [x] **2.1. Render Target Manager:**
    - Create a system to manage offscreen textures (`wgpu::TextureView`) matching the window size. *(in `backend/render_targets.rs`)*
    - Handle window resize events robustly.
- [x] **2.2. Math Isolation:**
    - Implement `math::calculate_gaussian_weights(sigma)` in pure Rust. *(in `math/blur.rs`)*
    - **Test:** Unit test ensuring weights sum to ~1.0 (Conservation of Energy). *(4 tests passing)*
- [x] **2.3. The Blur Shader (`blur.wgsl`):**
    - Implement a separable Gaussian Blur (Horizontal pass + Vertical pass). *(in `backend/shaders/blur.wgsl`)*
    - **Optimization:** Downsample the texture (1/2 or 1/4 size) before blurring to save bandwidth.
- [x] **2.4. The Ping-Pong Pipeline:**
    - Implement the render pass logic: `Scene -> Copy -> Blur H -> Blur V -> Composite`. *(in `backend/pipelines/blur.rs`, `backend/pipelines/blit.rs`)*
    - Compositor integration with multi-pass rendering. *(in `compositor/mod.rs`)*
- [x] **2.5. Glass Demo Example:**
    - Interactive demo showcasing blur effects with animated background. *(in `examples/glass_demo.rs`)*

### Phase 3: Text & Layout Bridge (COMPLETE)

*Goal: Make it usable for real content.*

- [x] **3.1. Taffy Integration:**
    - Create `Layout` struct wrapping `TaffyTree`. *(in `layout/mod.rs`)*
    - Map flex properties (Padding, Align, Gap) to Taffy.
    - Run `taffy.compute_layout()` and sync results to `QuadInstance.pos/size`.
- [x] **3.2. Cosmic-Text Integration:**
    - `TextRenderer` with font system and swash cache. *(in `text/mod.rs`)*
    - [x] `GlyphAtlas` with shelf-based bin packing for GPU texture atlas. *(in `text/atlas.rs`)*
    - [x] `TextInstance` buffer for glyph quad rendering. *(in `backend/buffers.rs`)*
    - [x] `TextPipeline` for text rendering. *(in `backend/pipelines/text.rs`)*
    - [x] `text.wgsl` shader for glyph atlas sampling. *(in `backend/shaders/text.wgsl`)*
    - [x] Compositor `render_text()` method for text on top of effects. *(in `compositor/mod.rs`)*
    - [x] Text demo example. *(in `examples/text_demo.rs`)*
- [x] **3.3. View-to-Layout Synchronization:**
    - [x] Layout properties in `Style` (width, height, flex_direction, gap, etc.). *(in `api/style.rs`)*
    - [x] `ViewTree` struct to manage View hierarchy and Taffy nodes. *(in `layout/mod.rs`)*
    - [x] Style-to-Taffy conversion with `convert_style_to_taffy()`.
    - [x] `generate_quads()` method to convert computed layout to `QuadInstance` list.
    - [x] Layout demo example showing responsive flexbox UI. *(in `examples/layout_demo.rs`)*

### Phase 4: Developer Experience (The API)

*Goal: A declarative, type-safe API for users.*

- [x] **4.1. The View Trait:**
    - Design a fluent API: `View::new().style(...).on_click(...)`. *(in `api/view.rs`)*
    - `Style` builder with background, corner_radius, border, shadow, padding, glass. *(in `api/style.rs`)*
    - `Color` with HDR support and sRGB conversion. *(in `api/color.rs`)*
- [x] **4.2. Stylized Rendering API:**
    - `TextureId` type for material system references. *(in `api/style.rs`)*
    - Transform builders: `.skew()`, `.rotate()`, `.rotate_degrees()`, `.transform()`.
    - Material builders: `.texture()`, `.grunge_texture()`, `.texture_scale()`, `.texture_tile()`.
    - Distortion builders: `.distortion()`, `.wobbly_edges()`.
    - Closure-based styling: `View::new().with_style(|s| s.skew(0.2).distortion(1.0))`.
- [x] **4.3. State Management:**
    - `Signal<T>` - Reactive value with automatic dependency tracking. *(in `api/state.rs`)*
    - `Effect` - Side effects that re-run when dependencies change.
    - `Computed<T>` - Derived values computed from signals.
    - Helper functions: `effect()`, `memo()`, `batch()`.
    - **Test:** 10 unit tests covering get/set, dependency tracking, lifecycle. *(10 tests passing)*
    - State demo example (terminal). *(in `examples/state_demo.rs`)*
    - Interactive UI demo with live rendering. *(in `examples/state_ui_demo.rs`)*
- [x] **4.4. Spring Physics:**
    - Implement `Spring` structs (`target`, `current`, `velocity`). *(in `math/spring.rs`)*
    - Ensure animations feel "organic" and interruptible, not linear. *(3 tests passing)*

### Phase 5: Production Readiness (COMPLETE)

*Goal: Accessibility and Testing.*

- [x] **5.1. Headless Testing:**
    - [x] `HeadlessContext` for GPU rendering without a window. *(in `backend/headless.rs`)*
    - [x] `TextureReadback` for GPU-to-CPU pixel transfer. *(in `backend/readback.rs`)*
    - [x] `GoldenTest` comparison utility with configurable tolerance. *(in `testing/golden.rs`)*
    - [x] `HeadlessTestHarness` combining context + comparison. *(in `testing/harness.rs`)*
    - [x] Integration tests: context creation, quad rendering, shadows, borders. *(in `tests/headless_render.rs` - 7 tests)*
    - [x] Fallback adapter logic: tries software renderer, falls back to any available GPU.
- [x] **5.2. AccessKit Integration:**
    - [x] `Role` enum with 28 semantic roles (Button, Slider, Dialog, etc.). *(in `a11y/node.rs`)*
    - [x] `AccessibilityAttrs` builder with label, description, states. *(in `a11y/node.rs`)*
    - [x] `AccessibilityTreeBuilder` to convert Views to AccessKit nodes. *(in `a11y/tree.rs`)*
    - [x] `build_node()` and `convert_role()` for AccessKit integration. *(in `a11y/tree.rs`)*
    - [x] `AccessibilityAction` enum and `convert_action()` for AT requests. *(in `a11y/tree.rs`)*
    - [x] View struct extended with `.label()`, `.role()`, `.a11y_description()`. *(in `api/view.rs`)*

### Phase 6: The "High-Refresh" Engine (COMPLETE)

*Goal: Guarantee 120fps+ on high-end displays.*

- [x] **6.1. Decoupled Simulation:**
    - `Engine` struct with configurable tick rate (default 240Hz). *(in `engine/mod.rs`)*
    - `update()` returns tick count and interpolation alpha.
    - Helper methods: `consume_tick()`, `interpolation_alpha()`, `reset()`, `tick_rate_hz()`. *(4 tests)*
- [x] **6.2. State Interpolation:**
    - `QuadState` for interpolatable properties (position, size, opacity, rotation). *(in `engine/interpolation.rs`)*
    - `InterpolatedQuad` tracks prev/current state for smooth transitions.
    - `InterpolatedState` collection manages scene with advance_all() and render(). *(4 tests)*
    - Angle interpolation handles wrap-around correctly.
- [x] **6.3. Mailbox Presentation:**
    - `PresentationMode` enum (Vsync, Mailbox, Immediate, FifoRelaxed). *(in `backend/renderer.rs`)*
    - `Renderer::with_presentation_mode()` constructor for low-latency setup.
    - `set_presentation_mode()` for runtime changes.
    - Automatic fallback to best available mode per surface capabilities.
- [x] **6.4. Damage Tracking (Dirty Rects):**
    - `DamageRegion` with union/intersection/clamp/expand operations. *(in `engine/damage.rs` - 7 tests)*
    - `DamageTracker` collects dirty regions during simulation.
    - `compute_scissor_region()` returns optimal scissor rect for GPU.
    - Automatic full redraw when damage exceeds configurable threshold.
- [x] **6.5. Demo Example:**
    - `high_refresh_demo.rs` showcasing 240Hz physics with interpolated rendering.
    - Toggle interpolation on/off to see the difference.
    - Cycle through presentation modes at runtime.
    - Damage region visualization.

---

## 6. Directory Structure

```
lumina/
├── src/
│   ├── a11y/            # Accessibility via AccessKit
│   │   ├── mod.rs       # Module exports
│   │   ├── node.rs      # Role, Live, AccessibilityAttrs types
│   │   └── tree.rs      # TreeBuilder, action conversion
│   ├── api/             # Public user-facing traits (View, Color, Style, Signal)
│   ├── backend/         # WGPU management
│   │   ├── mod.rs
│   │   ├── pipelines/   # Specific render pipelines (SDF, Text, Blur)
│   │   ├── shaders/     # WGSL source files
│   │   ├── buffers.rs   # Vertex/Instance buffer management
│   │   ├── headless.rs  # Headless GPU context for testing
│   │   └── readback.rs  # GPU texture readback utility
│   ├── compositor/      # The Render Graph logic (Pass management)
│   ├── engine/          # The High-Refresh Loop (Interpolation/Damage)
│   ├── layout/          # Taffy wrappers
│   ├── math/            # Pure logic (Blur weights, Color conversion, Physics)
│   ├── testing/         # Test utilities (cfg(test) only)
│   │   ├── mod.rs       # Module exports
│   │   ├── golden.rs    # Golden image comparison
│   │   └── harness.rs   # Headless test harness
│   ├── text/            # Cosmic-text wrapper
│   └── lib.rs
├── examples/
│   ├── hello_glass.rs   # Basic app
│   ├── benchmark.rs     # 10k items stress test
│   ├── glass_demo.rs    # Multi-pass blur effects
│   ├── text_demo.rs     # Text rendering
│   ├── layout_demo.rs   # Flexbox layout
│   ├── state_demo.rs    # Reactive state (terminal)
│   ├── state_ui_demo.rs # Reactive state with GPU
│   └── render_to_png.rs # Headless rendering to PNG files
└── tests/
    ├── headless_render.rs # Golden image integration tests
    └── golden/            # Golden image reference files
```

---

## 7. Future Proofing & Durability Notes

1. **Ray Tracing Ready:**
    - The use of **SDFs** (Signed Distance Fields) is deliberate. If `wgpu` exposes hardware ray tracing in the future, the Backend can be swapped to a Ray Marching renderer without changing the User API. This enables true refraction and global illumination.

2. **HDR Support:**
    - Use `wgpu::TextureFormat::Rgba16Float` for internal composition where possible to support High Dynamic Range (brightness > 1.0) on OLED displays.

3. **Security:**
    - **No Unsafe:** The public API must be 100% safe Rust.
    - **Shader Validation:** Use `naga` to validate shaders at runtime init to prevent GPU driver crashes.
    - **Resource Caps:** Implement limits on Texture Cache size to prevent VRAM exhaustion attacks.

---

## 8. Foundation Stewardship & Contribution

Lumina is architected for eventual transfer to community or foundation stewardship.

### Modular Ownership

Each module has clear boundaries enabling independent team ownership:

| Module | Responsibility | Dependencies |
| :--- | :--- | :--- |
| `api/` | Public types, user-facing API | None (leaf module) |
| `math/` | Pure algorithms (blur, physics) | None (testable without GPU) |
| `a11y/` | Accessibility tree generation | accesskit |
| `backend/` | GPU state, pipelines, shaders | wgpu |
| `compositor/` | Render graph orchestration | backend |
| `engine/` | Simulation/render loop | compositor |
| `layout/` | Flexbox/Grid integration | taffy |
| `text/` | Typography | cosmic-text |
| `testing/` | Test utilities (golden tests) | image (dev-dependency) |

### Contribution Guidelines

1. **All changes must maintain test coverage** - New features require tests
2. **Pure logic goes in `math/`** - Keep GPU-dependent code separate
3. **Document public items** - `#![warn(missing_docs)]` is enforced
4. **No unsafe in public API** - `#![deny(unsafe_code)]` is enforced

### Licensing

Dual-licensed under MIT and Apache-2.0 to maximize compatibility with downstream projects.
