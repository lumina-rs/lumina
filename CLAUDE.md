# Claude Code Context for Lumina
The year is 2025.
This file provides context for AI assistants working on the Lumina project.

## Why Lumina Exists

The Rust UI ecosystem has come a long way, but every framework ends up reimplementing the same low-level rendering infrastructure. **Lumina aims to be that shared foundation**—the compositor layer that handles GPU acceleration, visual effects, text, and accessibility—so framework authors can focus on what makes their projects unique.

## Lumina vs lumina-ui

Lumina is a **compositor**, not a widget toolkit.

| Belongs in **Lumina** | Belongs in **lumina-ui** |
|-----------------------|--------------------------|
| GPU rendering, shaders, pipelines | Buttons, text inputs, dropdowns |
| Text shaping & glyph atlas | Tooltips, popovers, modals |
| Layout engine (Taffy integration) | Form validation, input masking |
| Backdrop blur, shadows, effects | Theming, style presets |
| Accessibility bridges (AccessKit/ARIA) | Widget-level a11y semantics |
| Platform input (keyboard, mouse, touch) | Focus management, tab order |
| File dialogs, clipboard, system tray | File pickers with preview |

**Rule of thumb:** If it's about *how* pixels get to the screen, it's Lumina. If it's about *what* the user interacts with, it's lumina-ui.

## Core Principles

### 1. Excellence Over Expedience
Every detail matters. Anti-aliasing, frame pacing, text rendering, animation curves. When faced with "good enough" vs "correct," choose correct.

### 2. Linux First, Not Linux Also
Linux/Vulkan is the **primary** target. SteamOS/Steam Deck is a priority. Wayland-native, DRM/KMS support for embedded.

### 3. Reliability as a Feature
- **Memory Safety**: Pure Rust with `#![deny(unsafe_code)]` in public API
- **Predictable Behavior**: Every operation succeeds or returns a clear error
- **Exhaustive Testing**: 100% coverage target
- **API Stability**: Clear versioning and migration guides

### 4. Accessibility is Non-Negotiable
AccessKit on desktop, ARIA on web. Screen reader tested. If it's not accessible, it's not done.

### 5. Ergonomics First
**The best API is the one users don't have to think about.** Every public interface should feel obvious and require minimal boilerplate.

- **Always use the highest-level API available.** If `Renderer` exists, don't use `Compositor` directly. If `Renderer::from_arc_window()` exists, don't manually create device/queue/surface.
- **Hide complexity, expose simplicity.** Users shouldn't need to understand GPU internals to render a button. Coordinate conversion, HiDPI scaling, buffer management—these should be invisible.
- **One way to do common things.** If there are multiple ways to accomplish the same task, the simple way should be obvious and the complex way should only be needed for advanced use cases.
- **Examples are the API test.** If an example requires 60 lines of boilerplate, the API is wrong. Refactor until examples are clean.
- **Question every manual step.** If the user has to manually convert coordinates, manually manage scale factors, or manually wire up components that always go together—that's a missing convenience method.

#### Ergonomics Checklist

When writing or reviewing code, ask:
- [ ] Am I using the highest-level API that accomplishes this task?
- [ ] Could this be a one-liner instead of five lines?
- [ ] Does the user need to know implementation details to use this correctly?
- [ ] Is there a convenience method that should exist but doesn't?
- [ ] Would a new user understand this code without reading the docs?

## Pre-Release Status

**Lumina is pre-1.0. Breaking API changes are expected and encouraged.**

- **Breaking changes are free.** If an API is wrong, fix it. Don't add compatibility shims.
- **The only migration cost is updating examples.** The `examples/` directory is the only "downstream" code.
- **No backward-compatibility hacks.** No `_deprecated` suffixes, no re-exports of old names.

## Target Platforms (Priority Order)

1. **Linux/SteamOS (Vulkan)** - Primary target
2. Windows (DX12/Vulkan)
3. macOS (Metal)
4. Web (WebGPU/WebGL2)
5. iOS/Android - Planned
6. RISC-V Linux - Experimental (see `docs/RISC_V_SUPPORT.md`)

## Architecture

### Module Overview

| Module | Purpose |
|--------|---------|
| `api/` | Public types: View, Style, Color, Signal, shortcuts, events |
| `backend/` | WGPU GPU management, pipelines, shaders |
| `compositor/` | Multi-pass render orchestration |
| `engine/` | High-refresh loop, interpolation, damage tracking |
| `layout/` | Taffy layout integration, ViewTree with event dispatch |
| `math/` | Pure algorithms: spring physics, blur weights |
| `text/` | cosmic-text integration, glyph atlas |
| `a11y/` | AccessKit (desktop), ARIA bridge (web) |
| `web/` | WASM/Browser integration (wasm32 only) |
| `platform/drm/` | DRM/KMS direct rendering (Linux, `platform-drm` feature) |
| `platform/input/` | evdev input, touch gestures (Linux, `platform-drm` feature) |
| `platform/desktop/` | File dialogs, tray, menus, clipboard (`desktop` feature) |
| `testing/` | Headless harness, golden image comparison |

### Design Patterns

- **Retained Mode View Graph**: Users declare UI structure; Lumina handles efficient updates
- **Decoupled Loops**: Simulation (240Hz) and rendering (display refresh) run independently
- **State Interpolation**: Smooth animations by interpolating between simulation ticks
- **Instance Batching**: Single draw calls for thousands of shapes
- **Logical Coordinates**: All user-facing coordinates are in logical pixels; HiDPI scaling is automatic

### Shader Architecture

All shapes use Signed Distance Fields (SDFs) with a single unit quad instanced for all rendering. Shadows computed analytically in shader. Shaders in `src/backend/shaders/`.

**Shape Types:**

| Type | ID | SDF Function | Notes |
|------|----|--------------|-------|
| RoundedRect | 0 | `sd_rounded_box` | Per-corner radii, default shape |
| Ellipse | 1 | `sd_ellipse` | Circles, ovals |
| Polygon | 2 | `sd_polygon_rounded` | Triangles, hexagons, stars, etc. |
| Line | 3 | `sd_line` | Capsules with round/square/flat caps |

**Polygon Buffer:** Complex shapes (polygons, lines) store vertex data in a GPU storage buffer indexed by `polygon_id`. Use `Shape::triangle()`, `Shape::hexagon()`, `Shape::star()`, etc. to create shapes, then register with `compositor.polygons_mut().add_shape(&shape)`.

**Line Thickness:** For `Shape::Line`, thickness is specified in logical pixels via `.thickness()`. Element bounds define the "canvas" for the line, not the thickness. Example: `Shape::line_diagonal_down().thickness(4.0)` creates a 4px thick diagonal line regardless of element size.

### GPU Constraints

**Vertex Attribute Limit:** wgpu enforces a maximum of 16 vertex attribute locations (0-15). This is the lowest common denominator across D3D11, Vulkan, and Metal.

Current allocation:
- Locations 0-1: `QuadVertex` (position, uv)
- Locations 2-9: `QuadInstance` (8 attributes: position, size, rotation, scale, transform_origin, color, radii, material_flags)
- **Locations 10-15: Available** (6 slots free)

**QuadInstance is 108 bytes** using only 8 vertex attribute locations. For features needing additional per-instance data:

1. **Storage buffer (preferred)** - Follow the `material_id` → `MaterialBuffer` pattern. New data goes in a storage buffer, indexed by an ID field. This is how polygons will work (`polygon_id` → `PolygonBuffer`).

2. **Use available locations 10-15** - 6 free vec4 slots = 96 bytes available. Use for data that every instance needs.

3. **Separate pipeline** - For specialized instance types (e.g., text instances have their own `TextInstance` struct and pipeline).

**Bind Group Architecture (Post-Push Constants Migration):**

The SDF pipeline uses only 2 bind groups plus push constants:

| Slot | Contents | Notes |
|------|----------|-------|
| Push Constants | Viewport size, time, cursor position | 32 bytes, updated per-frame |
| Group 0 | Texture atlas + sampler | Or TextureArray for batched textures |
| Group 1 | Materials + Gradients storage buffers | Combined for single bind |

**This leaves 2 bind group slots free** for future features (animations, particles, mesh deformations, etc.).

**Required Device Features:**
- `wgpu::Features::PUSH_CONSTANTS` - Required for all Lumina rendering
- `max_push_constant_size: 128` - Set in device limits

**Late-Latching Cursor:** Pass cursor position via `RenderRequest::cursor` for minimum input-to-display latency. The cursor is encoded into push constants just before GPU submission.

**WGSL/Rust Struct Alignment Mismatch:** When creating structs shared between Rust and WGSL shaders, **never use `vec2<f32>` or `vec3<f32>` in WGSL storage buffers**. These types have different alignment requirements:

| Type | Rust `[f32; N]` | WGSL `vecN<f32>` |
|------|-----------------|------------------|
| 2 floats | 4-byte align | **8-byte align** |
| 3 floats | 4-byte align | **16-byte align** |
| 4 floats | 4-byte align | 16-byte align ✓ |

This causes silent size mismatches. A struct with `vec3<f32>` padding will be larger in WGSL than the "identical" Rust struct with `[f32; 3]`.

**Solution:** Use only `f32` and `vec4<f32>` in WGSL structs for storage buffers. Replace `vec2` with two `f32` fields, and `vec3` with three `f32` fields:

```wgsl
// BAD - causes alignment mismatch
shadow_offset: vec2<f32>,
_pad: vec3<f32>,

// GOOD - matches Rust [f32; 2] and [f32; 3] exactly
shadow_offset_x: f32,
shadow_offset_y: f32,
_pad_a: f32, _pad_b: f32, _pad_c: f32,
```

### Rendering Layer Architecture

Lumina has three rendering APIs layered for different use cases:

```
┌─────────────────────────────────────────────────────────────┐
│                        Renderer                              │
│              (convenience wrapper - owns GPU)                │
│                                                              │
│  • Owns: device, queue, surface, Compositor                 │
│  • API: frame().quads().backdrop().present()                │
│  • API: text("Hello").at(x,y).queue()                       │
│  • For: Apps that want "just works"                         │
└─────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌─────────────────────────────────────────────────────────────┐
│                       Compositor                             │
│              (universal foundation - borrows GPU)            │
│                                                              │
│  • Owns: Pipelines, render targets, text infrastructure     │
│  • Borrows: device, queue (passed to methods)               │
│  • API: render(RenderRequest) with backdrop support         │
│  • API: text("Hello").at(x,y).queue()                       │
│  • For: Game engines, OS shells, advanced users             │
└─────────────────────────────────────────────────────────────┘
                              │
                              ▼
┌─────────────────────────────────────────────────────────────┐
│                    wgpu (GPU abstraction)                    │
└─────────────────────────────────────────────────────────────┘
```

**ViewTree** is orthogonal—it generates quads and positioned text, which can be consumed by either layer:

```rust
// ViewTree generates data, Compositor renders it
let quads = tree.generate_quads();
let text = tree.generate_positioned_text();
compositor.queue_positioned_text(&text);
compositor.render(&device, &queue, RenderRequest { quads: &quads, ... })?;
```

**When to use which:**

| Persona | Uses | Why |
|---------|------|-----|
| Simple app | Renderer | Owns window, wants convenience |
| Game engine | Compositor | Shares wgpu context with Bevy/etc |
| OS compositor | Compositor | DRM/KMS, custom window management |
| Widget toolkit | Compositor | Framework needs full control |

## Implementation Status

### Complete (Phases 1-6, 8-10, 8.5, Shape Primitives)
- Visual Core (SDF renderer with stylized effects)
- **Shape Primitives** (ellipse, triangle, polygon, star, line, callout shapes)
- Compositor (multi-pass blur, backdrop effects)
- Text & Layout (cosmic-text, Taffy flexbox/grid)
- Developer API (View, Style, Signal/Effect/Computed, spring physics)
- Production Readiness (headless testing, AccessKit, pipeline pre-warming)
- High-Refresh Engine (240Hz physics, state interpolation, damage tracking)
- WASM/Web (TypeScript definitions, React/Vue/Svelte guides)
- Platform Integration (DRM/KMS, evdev input, touch gestures)
- Desktop Integration (shortcuts, file dialogs, tray, menus, clipboard)
- IME & International Input (ImeEvent, winit/web bridges, preedit styling)

For implementation details, see:
- `docs/MASTER_IMPLEMENTATION_PLAN.md` - Roadmap and phase overview
- `docs/PHASE_*_.md` - Detailed phase documentation

### In Progress / Planned
- Phase 11: Developer Tooling (hot-reload, inspector)
- Phase 12: Game Engine Integration (Bevy)
- Phase 13: Embedded Optimization

## Development Guidelines

### File Operations

**Always search before reading user-provided file paths.** When the user asks you to read a file by name (e.g., "read PERFORMANCE_OPTIMIZATION_PLAN.md"), do NOT assume it's in the project root. Instead:

1. Use `Glob` to search for the file: `**/*PERFORMANCE*.md` or similar
2. Then read the file at the correct path

This avoids the "file not found → search → found in docs/" cycle that wastes time every session.

### Gitignored Directories

The `docs/` directory is **gitignored**. Do not attempt to `git add` or commit files from `docs/`. These are internal planning documents, not versioned with the codebase.

### Rust Code Organization

**Keep modules focused and reasonably sized.** Monolithic files are hard to navigate, slow to compile incrementally, and make it harder to understand code structure.

#### File Size Guidelines

| Size | Action |
|------|--------|
| < 500 lines | Fine as-is |
| 500-800 lines | Consider splitting if natural boundaries exist |
| 800-1500 lines | Should split unless there's a strong reason not to |
| > 1500 lines | Must split - this is too large |

#### When to Split a Module

Split when you see natural boundaries:
- **By type**: Error types → `error.rs`, config types → `config.rs`
- **By responsibility**: Core logic vs helpers vs tests
- **By independence**: Code that could be tested/used independently

#### How to Split

1. Create new files in the same directory (e.g., `compositor/config.rs`)
2. Move types/impls to the new file
3. Update `mod.rs` to declare and re-export:
   ```rust
   mod config;
   pub use config::{BackdropConfig, BlurAlgorithm, MaterialQuality};
   ```
4. Keep `mod.rs` as a thin coordination layer (re-exports, module declarations)
5. Run `cargo test` to verify nothing broke

#### What NOT to Do

- Don't let files grow past 1500 lines "because it's working"
- Don't put all code in `mod.rs` - use named files for substantial implementations
- Don't create files with just one small struct - group related small types
- Don't split prematurely - wait for natural boundaries to emerge

#### Proactive Checks

When working on a module, check its size: `wc -l src/module/file.rs`

If you're adding significant code to a file already near the threshold, split first, then add. Don't wait until the file is 3000+ lines.

#### Example: Good Module Structure

```
compositor/
  mod.rs          # ~50 lines - re-exports only
  compositor.rs   # ~800 lines - main Compositor struct + impls
  config.rs       # ~300 lines - BackdropConfig, BlurAlgorithm, etc.
  error.rs        # ~60 lines - CompositorError
  overlay.rs      # ~200 lines - OverlayCompositor
```

### Code Standards

1. **No unsafe in public API** - `#![deny(unsafe_code)]`
2. **No panics** - Return `Result` or `Option`, never `panic!`, `unwrap()`, `expect()`, or `assert!` in library code. Panics are acceptable only in tests and examples.
3. **Testable math** - Pure logic in `math/` module
4. **Minimal dependencies** - Justify each dependency
5. **Document public items** - `#![warn(missing_docs)]`
6. **No unused code** - Never leave unused fields/variables/functions
7. **No shortcuts** - If something feels hacky, it probably is
8. **Keep modules focused** - Follow the file size guidelines above
9. **Ergonomics over internals** - When writing examples or tests, always use the highest-level API. If you find yourself writing boilerplate, add a convenience method instead.

### API Design Standards

**Reference `docs/API_DESIGN_STANDARDS.md` when designing any new public API.**

This document defines required patterns for:
- Error handling (Result types, actionable messages)
- Builder patterns for complex types
- Re-exports from crate root
- Naming conventions
- Documentation requirements

**Ergonomics requirements:**
- Every low-level API must have a high-level convenience wrapper
- Common multi-step operations should have single-method shortcuts
- Coordinate conversion, scaling, and buffer management should be invisible to users
- If an example needs manual setup that could be automated, add a convenience constructor

All new features must pass the API Review Checklist before merging.

### User Story Validation (CRITICAL)

**Before planning or implementing any new feature, validate it against the user stories in `docs/user_stories.md`.**

This prevents implementation oversights like the "shape primitives" gap—where we had clear user stories requiring triangles, circles, and polygons (dropdown indicators, play buttons, tooltip pointers) but only implemented rounded rectangles.

#### When Planning a New Feature

1. **List concrete UI elements** the feature enables or requires
2. **Map each element to user stories** - Which persona needs this?
3. **Check for missing primitives** - Does this feature assume capabilities we don't have?
4. **Document gaps** - If you find missing primitives, flag them before proceeding

#### Validation Checklist

For any feature touching visual rendering, ask:

- [ ] Can Sarah (Web) build a trading dashboard with this?
- [ ] Can Marcus (Desktop) build his synth UI with this?
- [ ] Can Elias (OS) build dropdown menus and tooltips with this?
- [ ] Can Alex (Game) build HUD elements with this?
- [ ] Can Ravi (Embedded) build touch controls with this?

If a user story requires something the feature doesn't provide, that's a gap to address.

#### After Completing a Phase

Run a user story audit:
1. Review `docs/USER_STORY_API_AUDIT.md`
2. Update the audit with newly implemented features
3. Identify any new gaps that emerged
4. Add gaps to the implementation plan before moving on

#### Example: What Should Have Happened with Shapes

When implementing the SDF renderer, the validation should have been:

> "Elias needs dropdown menus → dropdown menus have indicator triangles → **we need triangle shapes**"
> "Marcus wants play/pause buttons → play buttons are triangles → **we need triangle shapes**"
> "Ravi needs warning symbols → caution signs are triangles → **we need triangle shapes**"

This would have identified the shape primitives gap before it became technical debt.

### Plan Complete Data Flow (CRITICAL)

**When planning changes to data structures, trace the complete data flow through the system.** Don't stop at "update the struct"—follow the data to where it's consumed.

#### The Failure Pattern

A plan like this is incomplete:
1. ✅ Add `backdrop_blur` field to `QuadMaterial` struct
2. ✅ Update WGSL shader struct to match
3. ✅ Add builder method to `Material`
4. ❌ **Missing: How does the compositor extract and render backdrop regions?**

The data change was planned, but the *consumption* of that data was not.

#### Required Planning Steps

For any feature that changes data structures:

1. **Identify all consumers** - Who reads this data? Search for usages.
2. **Trace the render path** - For GPU data: Rust struct → buffer → shader → render pass → output
3. **Map integration points** - Where does this connect to existing systems?
4. **Plan the API** - How will users access this feature?

#### Planning Checklist for GPU Data Changes

- [ ] Rust struct updated
- [ ] WGSL shader struct matches (alignment!)
- [ ] Bind group visibility correct (VERTEX vs FRAGMENT vs VERTEX_FRAGMENT)
- [ ] Pipeline uses the data correctly
- [ ] Compositor/Renderer orchestrates the feature
- [ ] Public API exposes the feature
- [ ] Example demonstrates usage

#### Example: What Should Have Been Planned

For "embed BackdropConfig in materials":

1. ✅ Update `QuadMaterial` with blur fields
2. ✅ Update WGSL `QuadMaterial` struct
3. ⚠️ **Integration**: Compositor extracts backdrop regions from quads with `backdrop_blur_radius > 0`
4. ⚠️ **Integration**: Compositor renders multi-pass blur for extracted regions
5. ⚠️ **API**: Add `render_with_auto_backdrop()` or modify `render()` to detect materials
6. ⚠️ **Example**: Update material_gallery to use new API

Steps 3-6 were missed because the plan stopped at data structure changes.

#### Defensive Questions

Before finalizing any implementation plan, ask:

- "The data is now available—**who uses it and how?**"
- "If I add this field, **what code path renders it?**"
- "Does the existing render loop know about this feature?"

### Avoid Over-Engineering

- Only make changes that are directly requested or clearly necessary
- Don't add features, refactor code, or make "improvements" beyond what was asked
- Don't add error handling for scenarios that can't happen
- Don't create helpers or abstractions for one-time operations
- Don't design for hypothetical future requirements

### Refactoring: Preserve Behavior Exactly

**A refactor changes structure, not behavior.** When moving or reorganizing code:

1. **Copy first, adapt second.** Don't rewrite from scratch. Extract the existing implementation and modify only what's necessary for the new structure.

2. **Use git to reference the old code.** Before deleting old implementations:
   ```bash
   # Save the old implementation for reference
   git show HEAD:src/module/old_file.rs > /tmp/old_impl.rs
   # Or view specific functions
   git show HEAD:src/compositor/compositor.rs | grep -A 200 "fn render_with_backdrop"
   ```

3. **Verify behavior preservation.** If there's a visual demo or test that exercises the code, run it before AND after. The output should be identical.

4. **Watch for subtle logic differences:**
   - Different method variants (e.g., `encode_blur` vs `encode_blur_isolated`)
   - Missing calculations (e.g., `ExpandedRect`, UV adjustments)
   - Changed execution order (e.g., clear before vs after blur)
   - Lost parameters (e.g., `corner_radii`, `source_rect`)

5. **If the old code is complex, understand why.** Multi-pass rendering, isolated encode calls, and UV adjustments exist for reasons. Don't simplify them away.

#### Example: What NOT to Do

```rust
// OLD: Complex but correct
let expanded = ExpandedRect::new(region.rect, blur_radius, viewport);
let source_uv = expanded.source_uv_rect(viewport);
pipeline.encode_copy_isolated(encoder, queue, device, &params);

// WRONG: "Simplified" but broken
pipeline.encode_copy(encoder, queue, &params);  // Missing isolation, UV calc
```

#### Example: What TO Do

```rust
// Step 1: Copy the old implementation exactly
// Step 2: Change only the field access paths
let expanded = ExpandedRect::new(region.rect, config.blur_radius, viewport);
let source_uv = expanded.source_uv_rect(viewport);
resources.blit_pipeline.encode_copy_isolated(encoder, queue, device, &BlitCopyParams {
    source: scene_view,
    target: pool.blur_a_view(i),
    source_rect: Some(source_uv),  // Preserved from old code
    // ... rest preserved exactly
});
```

### Flag Code Smells

When implementing features or fixing bugs, **always flag code smells** you encounter, even if fixing them isn't part of the current task. Lumina is pre-1.0—now is the time to fix API issues.

#### Common Smells to Watch For

1. **Multiple methods doing similar things** - e.g., `render()`, `render_with_backdrop()`, `render_with_backdrop_regions()`. Users shouldn't need to understand internals to pick the right method.

2. **Parameter explosion** - Methods with 10+ parameters. Use builder pattern or config structs.

3. **Silent failures** - Code using `let _ = result` to ignore errors. Either handle or propagate.

4. **Leaky abstractions** - When users must understand implementation details to use an API correctly (e.g., knowing which pipeline preset is needed for `frosted_glass()`).

5. **Hidden dependencies** - Features that require specific pipelines/config but don't make this obvious at the call site.

6. **Primitive obsession** - Passing many loose parameters instead of a cohesive type.

7. **Abstraction bypass** - Code that reimplements or hardcodes values that an existing abstraction already handles (e.g., examples hardcoding `wgpu::PresentMode::AutoVsync` instead of using `PresentationMode::select_best()`). If an abstraction exists, use it.

8. **Using low-level API when high-level exists** - Examples or code using `Compositor` directly when `Renderer` would suffice, or manually creating `wgpu::Device`/`Queue` when `Renderer::from_arc_window()` handles it. Always prefer the highest-level API that accomplishes the task.

9. **Missing convenience methods** - When users must perform multi-step operations that always go together (e.g., manual coordinate conversion via `scale_factor()` when a `to_logical()` method should exist). If you see manual boilerplate, add a convenience method.

10. **Boilerplate in examples** - Examples requiring 50+ lines of setup before doing anything interesting. Examples are the API's report card—if they're verbose, the API needs work.

#### How to Flag

When you notice a smell:
1. Complete the current task (don't get sidetracked)
2. Mention the smell to the user with a concrete example
3. Ask if they want to address it now or later
4. If later, note it in this file under "Known Technical Debt"

#### Known Technical Debt

1. **`width_percent`/`height_percent` API is counterintuitive** - `width_percent(1.0)` sets `Dimension::Percent(1.0)` which means 1%, not 100%. Most graphics APIs use `1.0` to mean 100%. Should either:
   - Change to use 0.0-1.0 range where 1.0 = 100%
   - Rename to `width_percent_raw` and add `width_fraction(0.0..=1.0)`
   - Document clearly that the parameter is the actual percentage (1.0 = 1%, 100.0 = 100%)

2. **Root views require explicit pixel sizes** - Percentage-based sizing doesn't work for root views since there's no parent context. Users must use `Dimension::Px(width)` for root. Consider adding `Style::fill()` or similar that means "fill available space" and works correctly for roots.

3. **Hit testing doesn't bubble to parents** - When a child view (e.g., text label inside button) is clicked, hit testing returns the child, not the interactive parent. This breaks hover/pressed states for composite widgets. Need either:
   - `pointer_events: none` style property (like CSS)
   - Or automatic bubbling to find nearest interactive ancestor

4. **`Quad::to_instance()` vs `to_instance_with()` silent failure trap** - Having both `to_instance()` (no compositor) and `to_instance_with(compositor)` methods means users can easily use the wrong one. When `to_instance()` is used on quads with material effects (borders, shadows, gradients), the effects silently don't render - no error, just missing visuals. Consider:
   - Deprecating `to_instance()` and requiring compositor for all conversions
   - Or making `to_instance()` panic/warn when `has_effects()` is true
   - Or renaming to `to_instance_without_materials()` to make the limitation obvious

5. **ViewTree → Rendering flow is disconnected** - `ViewTree::generate_quads()` returns `Vec<Quad>`, but there's no obvious path to render them with material support. Users must know to call `to_instance_with(compositor)` on each quad. The natural flow `tree.generate_quads().iter().map(|q| q.into()).collect()` silently breaks material effects. Consider:
   - Adding `ViewTree::generate_instances(&mut compositor)` that returns `Vec<QuadInstance>` directly
   - Or `Compositor::render_quads(&[Quad])` that handles conversion internally
   - Or documenting this prominently in ViewTree

### No Workarounds for Architectural Issues

**Never implement a "quick fix" that masks an architectural problem.** When debugging reveals a design flaw, stop and document it rather than papering over it.

#### Signs You're About to Create a Workaround

1. **Unused parameters** - Adding `_queue` or `_device` because the "fix" changes how resources are managed
2. **Per-frame allocations** - Creating temporary buffers/bind groups to avoid shared state issues
3. **Special-case branches** - `if region_count > 1 { /* different path */ }`
4. **Copy-paste with modifications** - Duplicating a function to add "isolated" behavior

#### What to Do Instead

1. **Stop implementing** - Don't commit a workaround
2. **Document the issue** - Create a handover doc in `docs/` explaining:
   - The bug and reproduction steps
   - Root cause analysis
   - Design options with pros/cons
   - Your recommendation
3. **Ask the user** - Present the architectural decision that needs to be made
4. **Track it** - Add to Known Technical Debt above

#### Example: What NOT to Do

```rust
// BAD: "Quick fix" that creates per-call allocations
pub fn encode_composite_with_source_rect(&self, ...) {
    // Create temporary buffer to avoid race condition
    let temp_buffer = device.create_buffer_init(...);  // Per-frame allocation!
    let temp_bind_group = device.create_bind_group(...);
    // ...
}
```

#### Example: What TO Do

1. Identify the root cause (shared uniform buffer + multiple encodes)
2. Document design options (dynamic uniforms, push constants, instance buffer, etc.)
3. Create handover doc with recommendation
4. Let user decide the architectural direction

This ensures we fix problems properly rather than accumulating hidden complexity.

### Providing Recommendations

When analyzing plans, reviewing designs, or answering questions with multiple approaches:

1. **Always provide a recommendation** - Don't present options without stating which you recommend and why. The user can always choose differently, but presenting options without guidance wastes time. Don't include options that are obviously bad like "smallest footprint, most work for users". That's not helpful and wastes time.

2. **Examine reference implementations first** - Before recommending a structure or pattern, check how Apple (CALayer, SwiftUI), CSS, or the dominant framework in the domain solves the same problem. If they all use a flat structure, that's a strong signal.

3. **Consider user workflows and future goals** - Ask "what does this block?" and "what will users want to combine?" A recommendation that creates artificial constraints is wrong even if it's technically elegant.

4. **State your confidence level** - If you're confident in a recommendation, say so. If you're uncertain, explain what would change your mind.

5. **Don't hedge to avoid being wrong** - A clear recommendation that gets rejected is more valuable than a list of options that leads to extended back-and-forth discussion.

**Example of what NOT to do:**
```
Here are three options:
- Option A: Enum with variants
- Option B: Flat struct
- Option C: Composition

Each has tradeoffs. Which would you prefer?
```

**Example of what TO do:**
```
Recommendation: Option B (flat struct)

Rationale: Apple's CALayer uses flat properties for effects because they need
to be freely combinable. An enum would block texture + backdrop combinations
that users will want.

Option A would work if these were truly mutually exclusive, but they aren't.
Option C seems DRY but creates ambiguous semantics.

Do you agree?
```

### Testing Strategy

- **Unit tests**: Pure logic in `math/` module
- **Integration tests**: In `tests/` directory
- **Golden tests**: GPU rendering compared to known-good images
- **Headless testing**: Using wgpu software backend
- **Real hardware testing**: Not just CI—test on actual Linux machines

#### Running Tests

```bash
# Run all library unit tests (requires testing feature for full coverage)
cargo test --features testing --lib

# Run a specific test module
cargo test --features testing --lib region_blur

# Run integration tests (in tests/ directory)
cargo test --features testing

# Quick check without GPU tests
cargo test --lib

# Golden image tests (require GPU, marked #[ignore])
cargo test --features testing -- --ignored

# Create/update golden baselines (run when adding new visual tests)
UPDATE_GOLDEN=1 cargo test --features testing -- --ignored
```

**Golden Test Workflow:**
1. New golden tests start with no baseline images
2. First run with `UPDATE_GOLDEN=1` creates the baseline PNGs in `tests/golden/`
3. Subsequent runs compare rendered output against baselines
4. If a test fails, examine the diff to determine if it's a regression or intentional change
5. Re-run with `UPDATE_GOLDEN=1` to accept new baselines after intentional changes

**Golden Tests for New Visual Features (CRITICAL):**

When implementing any new visual feature (effects, materials, shapes, animations), you MUST create golden tests as part of the implementation—not as an afterthought. A visual feature without golden tests is not complete.

Why this matters: Without golden tests, visual bugs can ship undetected. For example, a displacement effect implementation once had alpha values of ~0.004 (essentially invisible), but because there were no golden tests, the bug wasn't caught—the demo "ran" and showed *something* (a specular highlight), so it appeared to work.

**Checklist for new visual features:**
- [ ] Create golden test covering the feature's expected visual output
- [ ] Run with `UPDATE_GOLDEN=1` to generate baseline
- [ ] Visually inspect the generated PNG to verify it matches expectations
- [ ] If the output looks wrong, fix the implementation before proceeding
- [ ] For animated effects, test at specific time values (use `render_and_compare_at_time`)

The `testing` feature flag is required because:
- Integration tests in `tests/` import `lumina::testing` module
- The testing module is gated behind `#[cfg(any(test, feature = "testing"))]`
- Without `--features testing`, integration tests fail to compile

### Debugging Visual Issues

**Always create golden image tests to reproduce visual bugs.** Don't rely on user screenshots or verbal descriptions—create automated tests that capture the exact issue.

#### Why Golden Tests for Debugging

1. **Faster iteration**: Run tests repeatedly without asking user to take screenshots
2. **Exact reproduction**: Test captures the precise rendering conditions
3. **Verification**: Confirms fix actually works before claiming success
4. **Regression prevention**: Test remains to catch future regressions

#### Debugging Workflow

1. **Reproduce first**: Create a minimal test case that exhibits the bug
   ```rust
   #[test]
   #[ignore]
   fn repro_visual_bug_xyz() {
       let mut harness = CompositorTestHarness::new(400, 300);
       // ... exact setup that triggers the bug
       harness.save_png("tests/golden/debug/bug_xyz.png", &pixels);
   }
   ```

2. **Examine the output**: Read the PNG with the Read tool to see exactly what's rendered

3. **Iterate on hypotheses**: Modify the test, re-run, check output—without user involvement

4. **Verify the fix**: After fixing, the test output should show correct rendering

#### Example: Corner Radii Bug

The corner radii bug was found by:
1. Creating `material_gallery_rose_gold_replica` test that exactly replicated the card structure
2. Examining the PNG output to see which corners were square vs rounded
3. Tracing through the shader logic to find the inverted quadrant selection
4. Fixing the shader and re-running the test to verify

**Key lesson**: The test revealed that only top-left corners were rendering correctly—a pattern that immediately pointed to the quadrant selection logic in `sd_rounded_box()`.

### Performance Targets

**For full competitive analysis and testing strategy, see `docs/PERFORMANCE_TARGETS_HANDOVER.md`.**

Lumina aims to match or exceed platform-native compositors (Core Animation, DWM).

| Metric | Target | Comparison |
|--------|--------|------------|
| Quad throughput (60Hz) | 50,000+ | Core Animation struggles at 400+ layers |
| Frame render time | <4ms (60Hz), <2ms (120Hz) | Flutter/Impeller: 6.57ms avg |
| Input-to-pixel latency | <8ms | Windows DWM adds 7-16ms |
| Memory per element | <200 bytes | Current QuadInstance: 108 bytes |
| Draw calls (shapes) | 1 | Single instanced draw for all quads |
| Full-screen blur (1080p) | <2ms | Dual-filter downsampling |
| Hot path allocations | 0 | No GC pauses, predictable timing |

**What this enables:**
- **240Hz gaming overlays** — 4.2ms frame budget, ~0.5ms Lumina overhead leaves 3.7ms for your logic
- **120Hz music software** — Low latency critical for DAWs and audio visualization
- **Trading dashboards** — Thousands of real-time updating elements
- **Embedded kiosks** — Predictable timing on resource-constrained hardware

**Architectural advantages:**
- Single draw call via GPU instancing (no IPC per element like Core Animation)
- SDF rendering avoids tessellation (unlike Flutter's path rendering)
- Precompiled shaders eliminate runtime compilation stutter
- Direct surface rendering bypasses OS compositor latency
- Zero-copy GPU data eliminates per-frame serialization overhead

### Why Zero-Copy Matters

Lumina uses `bytemuck` for zero-copy GPU data transfer. The `QuadInstance` struct (108 bytes) is laid out identically in Rust and WGSL, enabling direct pointer casts instead of serialization:

```rust
// Zero-copy: O(1) pointer cast, no allocation
queue.write_buffer(&buffer, 0, bytemuck::cast_slice(&quads));
```

**Without zero-copy** (serializing 50K quads per frame):
| Frame Rate | Frame Budget | Serialization Cost | Budget Consumed |
|------------|--------------|-------------------|-----------------|
| 60 Hz | 16.6 ms | 3-5 ms | 20-30% |
| 120 Hz | 8.3 ms | 3-5 ms | **36-60%** |
| 240 Hz | 4.2 ms | 3-5 ms | **Exceeds budget** |

At 50K quads × 108 bytes = 5.15 MB per frame, serialization would require:
- 1.55M field accesses per frame
- Per-frame heap allocation of 5+ MB staging buffer
- Double memory bandwidth (read quads → write staging → driver reads staging)

This is why 240Hz rendering is architecturally impossible without zero-copy—the CPU overhead alone would exceed the frame budget before any GPU work begins.

Run `cargo run --release --example benchmark` to verify on your hardware.

## Key Dependencies

| Crate | Why |
|-------|-----|
| `wgpu` | Portable GPU abstraction |
| `winit` | Cross-platform windowing |
| `taffy` | Pure Rust Flexbox/Grid |
| `cosmic-text` | Text shaping from System76 |
| `accesskit` | Native accessibility |
| `glam` | SIMD math |
| `bytemuck` | Zero-cost buffer casting |

**No C dependencies in the core. No cmake. No pkg-config nightmares.**

## Common Tasks

### Adding a new pipeline
1. Create file in `src/backend/pipelines/`
2. Add shader in `src/backend/shaders/`
3. Export from `src/backend/pipelines/mod.rs`

### Adding a new math utility
1. Add to `src/math/`
2. Include unit tests in same file
3. Export from `src/math/mod.rs`

### Modifying the public API
1. Update types in `src/api/`
2. Update exports in `src/lib.rs`
3. Update this CLAUDE.md if significant
4. Update README.md examples if affected

### Splitting an oversized module
When a module exceeds ~1000 lines, split it:
1. Identify natural boundaries (types, responsibilities, independence)
2. Create new files in the module directory
3. Move code to new files, keeping imports working
4. Update `mod.rs` to declare submodules and re-export public items
5. Run `cargo test` to verify nothing broke
6. Commit message: "Refactor: Split X module into focused submodules"

## Documentation Sync Checklist

When making significant changes, update:
- [ ] This file (CLAUDE.md) - for high-level guidance
- [ ] README.md - keep roadmap and features current
- [ ] docs/MASTER_IMPLEMENTATION_PLAN.md - if roadmap changes
- [ ] Module-level doc comments

**README/CLAUDE.md Sync Rule**: When updating implementation status in CLAUDE.md, update the README.md roadmap table to match.

---

## Remember

When in doubt, choose quality. When facing a shortcut, take the long way. When something feels "good enough," ask if we can make it excellent.

This is infrastructure meant to be shared. The extra effort compounds—not just for us, but for everyone who builds on top of it.
