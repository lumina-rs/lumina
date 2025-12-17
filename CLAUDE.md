# Claude Code Context for Lumina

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

## Implementation Status

### Complete (Phases 1-6, 8-10)
- Visual Core (SDF renderer with stylized effects)
- Compositor (multi-pass blur, backdrop effects)
- Text & Layout (cosmic-text, Taffy flexbox/grid)
- Developer API (View, Style, Signal/Effect/Computed, spring physics)
- Production Readiness (headless testing, AccessKit)
- High-Refresh Engine (240Hz physics, state interpolation, damage tracking)
- WASM/Web (TypeScript definitions, React/Vue/Svelte guides)
- Platform Integration (DRM/KMS, evdev input, touch gestures)
- Desktop Integration (shortcuts, file dialogs, tray, menus, clipboard)

For implementation details, see:
- `docs/MASTER_IMPLEMENTATION_PLAN.md` - Roadmap and phase overview
- `docs/PHASE_*_.md` - Detailed phase documentation

### In Progress / Planned
- Phase 8.5: IME & International Text Input
- Phase 11: Developer Tooling (hot-reload, inspector)
- Phase 12: Game Engine Integration (Bevy)
- Phase 13: Embedded Optimization

## Development Guidelines

### Code Standards

1. **No unsafe in public API** - `#![deny(unsafe_code)]`
2. **Testable math** - Pure logic in `math/` module
3. **Minimal dependencies** - Justify each dependency
4. **Document public items** - `#![warn(missing_docs)]`
5. **No unused code** - Never leave unused fields/variables/functions
6. **No shortcuts** - If something feels hacky, it probably is

### API Design Standards

**Reference `docs/API_DESIGN_STANDARDS.md` when designing any new public API.**

This document defines required patterns for:
- Error handling (Result types, actionable messages)
- Builder patterns for complex types
- Re-exports from crate root
- Naming conventions
- Documentation requirements

All new features must pass the API Review Checklist before merging.

### Avoid Over-Engineering

- Only make changes that are directly requested or clearly necessary
- Don't add features, refactor code, or make "improvements" beyond what was asked
- Don't add error handling for scenarios that can't happen
- Don't create helpers or abstractions for one-time operations
- Don't design for hypothetical future requirements

### Providing Recommendations

When analyzing plans, reviewing designs, or answering questions with multiple approaches:

1. **Always provide a recommendation** - Don't present options without stating which you recommend and why. The user can always choose differently, but presenting options without guidance wastes time.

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

### Performance Targets

- 10,000+ quads at 60fps baseline
- Instance batching, avoid per-shape draw calls
- Downsample before blur operations
- Damage tracking for partial redraws
- Zero allocations in the hot render path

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
