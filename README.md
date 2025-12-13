# Lumina

**A high-fidelity, pure Rust UI compositor for the post-C++ era.**

[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](LICENSE)
[![Rust Version](https://img.shields.io/badge/rust-1.88%2B-orange.svg)](https://www.rust-lang.org/)

Lumina is a type-safe, memory-safe, and highly performant UI rendering foundation built on modern graphics APIs. It aims to advance the state of the art in UI frameworks by providing a robust, future-extensible foundation that the software development community can build upon.

## Vision

The goal of Lumina is to solve fundamental UI rendering problems once and well, so developers don't need to constantly reinvent the wheel. We're building:

- **A durable foundation**: Maximum test coverage, minimal external dependencies, and clean separation of concerns
- **Future-proof architecture**: Built on Signed Distance Fields (SDFs) for infinite resolution scaling and compatibility with future Ray Tracing pipelines
- **Cross-platform by default**: Desktop (Vulkan/Metal/DX12), Web (WebGL2/WebGPU), and embedded game engine overlays

## Philosophy: UI That Just Works

**Lumina's goal is to be fully secure, safe software that people can depend on.**

UI should not be a development concern—it should "just work." When you use Lumina, you should be able to focus your attention on higher-level app development, confident that the UI layer is reliable, predictable, and correct.

| Principle | What It Means |
|-----------|---------------|
| **Memory Safety** | Pure Rust with `#![deny(unsafe_code)]` in public API. No undefined behavior, no data races. |
| **Predictable Behavior** | Every operation succeeds or returns a clear error. No silent failures, no panics. |
| **Exhaustive Testing** | 100% test coverage target. If it's not tested, it doesn't ship. |
| **API Stability** | Clear versioning, deprecation warnings, migration guides. Upgrade with confidence. |
| **Platform Consistency** | Same behavior across Desktop, Web, Game Engine, and Embedded targets. |

Lumina is infrastructure. Reliability matters more than cleverness.

## Key Features

### Visual Effects
- Real-time background blur, shadows, and layered compositing
- SDF-based rendering for crisp shapes at any resolution
- HDR support for OLED displays
- Targeting **120fps+** on 4K/High-DPI displays

### Stylized Rendering
Lumina goes beyond clean rectangles to support highly customized visual aesthetics:

- **Affine Transforms**: Skew/shear and rotation for dynamic, angular UI elements
- **Texture Materials**: Blend textures with vector colors for grunge, ornate, or weathered effects
- **SDF Distortion**: Procedural noise creates wobbly, hand-painted edge effects
- **All GPU-accelerated**: Zero-branch shader design maintains 120fps target

### Architecture
- **Retained Mode View Graph**: Declarative UI composition that compiles to efficient render lists
- **Decoupled Simulation/Render Loops**: Physics and layout run at fixed tick rates while rendering runs at display refresh rate
- **State Interpolation**: Smooth animations without frame-rate coupling
- **Damage Tracking**: Only re-render what changed

### Developer Experience
- 100% safe Rust public API
- Fluent, type-safe styling API
- Spring-based animations for organic, interruptible motion
- Full accessibility support via AccessKit

## Platform Support

| Platform | Backend | Status |
|----------|---------|--------|
| Linux/SteamOS | Vulkan | Primary target |
| Windows | DX12/Vulkan | Supported |
| macOS | Metal | Supported |
| Web | WebGPU/WebGL2 | Supported |
| iOS | Metal | Planned |
| Android | Vulkan | Planned |

### SteamOS Compatibility

Lumina is designed with SteamOS in mind as a primary deployment target. The Vulkan backend ensures optimal performance on Steam Deck and future SteamOS devices. The library prioritizes:

- Efficient GPU utilization for battery life
- Controller-friendly accessibility patterns
- Low-overhead rendering for consistent frame times

## Quick Start

Add Lumina to your `Cargo.toml`:

```toml
[dependencies]
lumina = "0.1"
```

Basic usage:

```rust
use lumina::{View, Style, Color};

let ui = View::new()
    .style(
        Style::new()
            .background(Color::from_hex(0x1a1a2e).with_alpha(0.8))
            .corner_radius(16.0)
            .glass(20.0)  // Enable background blur
            .padding(24.0)
            .shadow(20.0, Color::BLACK.with_alpha(0.3), [0.0, 8.0]),
    )
    .child(
        View::new()
            .style(Style::new()
                .background(Color::WHITE.with_alpha(0.1))
                .corner_radius(8.0))
    );
```

### Stylized UI Examples

```rust
use lumina::{View, Style, Color, TextureId};

// Dynamic slanted menu item
let menu_item = View::new()
    .with_style(|s| s
        .background(Color::from_rgb(0.9, 0.1, 0.2))
        .skew(0.3)                    // Horizontal shear
        .corner_radius(4.0)
        .shadow(8.0, Color::BLACK.with_alpha(0.5), [4.0, 4.0]));

// Weathered parchment panel with grunge overlay
let aged_panel = View::new()
    .with_style(|s| s
        .background(Color::from_rgb(0.95, 0.9, 0.8))
        .grunge_texture(TextureId(1), 0.4)  // Blend with texture
        .wobbly_edges(1.5)                   // Hand-painted edge effect
        .corner_radius(2.0));

// Rotated notification badge
let badge = View::new()
    .with_style(|s| s
        .background(Color::from_rgb(1.0, 0.4, 0.0))
        .rotate_degrees(-5.0)
        .corner_radius(12.0));

// Combining transforms for complex effects
let stylized_card = View::new()
    .with_style(|s| s
        .background(Color::from_hex(0x2d2d44))
        .transform(0.15, 0.05)        // Skew + slight rotation
        .texture(TextureId(2), 0.2)   // Subtle texture overlay
        .texture_tile(3.0)            // Tile the texture
        .distortion(0.8)              // Organic edges
        .border(2.0, Color::WHITE.with_alpha(0.3))
        .shadow(16.0, Color::BLACK.with_alpha(0.4), [8.0, 12.0]));
```

## Architecture Overview

```
                              User App Code
                                    │
                                    ▼
                         ┌─────────────────────┐
                         │     View Graph      │  Retained mode UI tree
                         │      (Arena)        │
                         └──────────┬──────────┘
                                    │
               ┌────────────────────┼────────────────────┐
               ▼                    ▼                    ▼
        ┌────────────┐       ┌────────────┐       ┌────────────┐
        │   Taffy    │       │   Spring   │       │   Style    │
        │   Layout   │       │  Physics   │       │  Resolver  │
        └─────┬──────┘       └─────┬──────┘       └─────┬──────┘
              └────────────────────┼────────────────────┘
                                   ▼
                    ┌──────────────────────────┐
                    │   Interpolated State     │  Render Loop (120Hz+)
                    └────────────┬─────────────┘
                                 ▼
                    ┌──────────────────────────┐
                    │    Instance Buffer       │  QuadInstance[]
                    │  pos, size, color, radii │
                    │  transform_style, texture│
                    └────────────┬─────────────┘
                                 ▼
                    ┌──────────────────────────┐
                    │     GPU Submission       │
                    └────────────┬─────────────┘
                                 ▼
┌────────────────────────────────────────────────────────────────────┐
│                        WGPU RENDER PASS                            │
└────────────────────────────────────────────────────────────────────┘
```

## Graphics Processing Pipeline

The SDF shader processes each quad instance through these stages:

```
┌─────────────────────────────────────────────────────────────────────────────┐
│                           VERTEX SHADER (vs_main)                           │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                             │
│  ┌─────────────┐    ┌─────────────────┐    ┌──────────────────┐            │
│  │ Unit Quad   │───▶│ Shadow Expand   │───▶│ Affine Transform │            │
│  │ (2 tris)    │    │ (padding)       │    │ (skew + rotate)  │            │
│  └─────────────┘    └─────────────────┘    └────────┬─────────┘            │
│                                                      │                      │
│                                          ┌──────────▼──────────┐           │
│                                          │   NDC Projection    │           │
│                                          │   + Y-flip          │           │
│                                          └──────────┬──────────┘           │
│                                                      │                      │
└──────────────────────────────────────────────────────┼──────────────────────┘
                                                       │
                                                       ▼
┌─────────────────────────────────────────────────────────────────────────────┐
│                          FRAGMENT SHADER (fs_main)                          │
├─────────────────────────────────────────────────────────────────────────────┤
│                                                                             │
│  ┌──────────────────────────────────────────────────────────────────────┐  │
│  │                         DISTORTION STAGE                              │  │
│  │  ┌─────────────┐    ┌─────────────────┐    ┌───────────────────┐     │  │
│  │  │ UV Coords   │───▶│ FBM Noise       │───▶│ Offset Local Pos  │     │  │
│  │  │             │    │ (3 octaves)     │    │ (wobbly edges)    │     │  │
│  │  └─────────────┘    └─────────────────┘    └─────────┬─────────┘     │  │
│  └──────────────────────────────────────────────────────┼───────────────┘  │
│                                                         ▼                   │
│  ┌──────────────────────────────────────────────────────────────────────┐  │
│  │                           SHADOW PASS                                 │  │
│  │  ┌─────────────────┐    ┌─────────────────┐    ┌─────────────────┐   │  │
│  │  │ Offset Position │───▶│ sd_rounded_box  │───▶│ smoothstep      │   │  │
│  │  │ (shadow_offset) │    │ (SDF)           │    │ (soft falloff)  │   │  │
│  │  └─────────────────┘    └─────────────────┘    └────────┬────────┘   │  │
│  └─────────────────────────────────────────────────────────┼────────────┘  │
│                                                            ▼                │
│  ┌──────────────────────────────────────────────────────────────────────┐  │
│  │                         MAIN SHAPE SDF                                │  │
│  │  ┌─────────────────┐    ┌─────────────────┐    ┌─────────────────┐   │  │
│  │  │ Distorted Pos   │───▶│ sd_rounded_box  │───▶│ AA Edge         │   │  │
│  │  │                 │    │ (per-corner r)  │    │ (fwidth)        │   │  │
│  │  └─────────────────┘    └─────────────────┘    └────────┬────────┘   │  │
│  └─────────────────────────────────────────────────────────┼────────────┘  │
│                                                            ▼                │
│  ┌──────────────────────────────────────────────────────────────────────┐  │
│  │                        UBER MATERIAL                                  │  │
│  │  ┌───────────────┐    ┌───────────────┐    ┌───────────────────┐     │  │
│  │  │ Vector Color  │    │ Texture       │    │                   │     │  │
│  │  │ (instance)    │───▶│ Sample        │───▶│ mix() by          │     │  │
│  │  │               │    │ (atlas UV)    │    │ texture_mix       │     │  │
│  │  └───────────────┘    └───────────────┘    └─────────┬─────────┘     │  │
│  │                                                      │               │  │
│  │                           ┌───────────────────────────┘               │  │
│  │                           ▼                                           │  │
│  │                 ┌───────────────────┐                                │  │
│  │                 │ Grunge Alpha Mask │  (texture.a modulates output)  │  │
│  │                 └─────────┬─────────┘                                │  │
│  └───────────────────────────┼──────────────────────────────────────────┘  │
│                              ▼                                              │
│  ┌──────────────────────────────────────────────────────────────────────┐  │
│  │                         BORDER PASS                                   │  │
│  │  ┌─────────────────┐    ┌─────────────────┐    ┌─────────────────┐   │  │
│  │  │ Inner SDF       │───▶│ Border Mask     │───▶│ mix() colors    │   │  │
│  │  │ (size - width)  │    │ (smoothstep)    │    │                 │   │  │
│  │  └─────────────────┘    └─────────────────┘    └────────┬────────┘   │  │
│  └─────────────────────────────────────────────────────────┼────────────┘  │
│                                                            ▼                │
│  ┌──────────────────────────────────────────────────────────────────────┐  │
│  │                       FINAL COMPOSITE                                 │  │
│  │                                                                       │  │
│  │              shadow ──mix()──▶ shape ──▶ OUTPUT COLOR                │  │
│  │                                                                       │  │
│  └──────────────────────────────────────────────────────────────────────┘  │
│                                                                             │
└─────────────────────────────────────────────────────────────────────────────┘

Performance: All stages use branchless mix()/step() operations for GPU efficiency.
```

## Project Structure

```
lumina/
├── src/
│   ├── api/          # Public user-facing traits (View, Color, Style)
│   ├── backend/      # WGPU management and pipelines
│   ├── compositor/   # Render graph logic
│   ├── engine/       # High-refresh loop (interpolation/damage)
│   ├── layout/       # Taffy wrappers
│   ├── math/         # Pure logic (blur, physics, color)
│   └── text/         # Cosmic-text wrapper
├── examples/         # Usage examples
└── tests/            # Integration tests
```

## Design Principles

1. **No Unsafe in Public API**: The public API is 100% safe Rust
2. **Minimal Dependencies**: Only battle-tested, well-maintained crates
3. **Separation of Concerns**: Pure math logic is testable without GPU
4. **Performance by Default**: Optimized for the common case

## Roadmap

See [docs/MASTER_IMPLEMENTATION_PLAN.md](docs/MASTER_IMPLEMENTATION_PLAN.md) for the detailed implementation roadmap.

### Current Status

| Phase | Description | Status |
|-------|-------------|--------|
| Phase 1 | Visual Core (SDF Renderer) | ✅ Complete |
| Phase 2 | Compositor (Blur & Effects) | ✅ Complete |
| Phase 3 | Text & Layout Integration | ✅ Complete |
| Phase 4 | Developer API | ✅ Complete |
| Phase 5 | Production Readiness | ✅ Complete |
| Phase 6 | High-Refresh Engine | ✅ Complete |
| **Phase 7** | API Ergonomics & Widget System | **Next** |
| Phase 8 | WASM/Web Platform | Planned |
| Phase 9 | Platform Integration | Planned |
| Phase 10 | Developer Tooling | Planned |
| Phase 11 | Game Engine Integration | Planned |
| Phase 12 | Embedded Systems | Planned |

### Completed
- [x] Project structure and module scaffolding
- [x] API types (View, Style, Color, TextureId) with fluent builder pattern
- [x] Buffer definitions (QuadVertex, QuadInstance with extended attributes)
- [x] SDF shader with rounded rectangles, borders, and shadows
- [x] **Stylized Rendering Pipeline:**
  - [x] Affine transforms (skew/shear + rotation) in vertex shader
  - [x] Uber-material system with texture/color blending
  - [x] SDF distortion via FBM noise for wobbly/hand-painted edges
  - [x] Grunge texture masking for weathered effects
  - [x] Branchless GPU implementation (mix/step patterns)
- [x] Spring physics for organic animations
- [x] Gaussian blur weight calculation (math module)
- [x] Engine scaffolding with decoupled simulation/render loops
- [x] Layout integration with Taffy
- [x] Text renderer scaffolding with cosmic-text

### Next Steps
- [ ] WGPU surface integration with winit
- [ ] Instance buffer management
- [ ] Render loop implementation
- [ ] Performance verification (10k quads @ 60fps)

## Contributing

Lumina is designed for community contribution and eventual foundation stewardship.

### Module Ownership

Each module has clear boundaries enabling independent work:

| Module | Purpose | Can work in isolation? |
|--------|---------|------------------------|
| `math/` | Pure algorithms (blur, physics) | Yes - no GPU needed |
| `api/` | Public types (View, Style, Color) | Yes - no dependencies |
| `backend/` | GPU pipelines and shaders | Requires wgpu |
| `layout/` | Flexbox/Grid integration | Requires taffy |
| `text/` | Typography | Requires cosmic-text |

### Getting Started

```bash
# Clone and build
git clone https://github.com/example/lumina
cd lumina
cargo build

# Run tests (no GPU required for math tests)
cargo test

# Run examples
cargo run --example hello_glass
```

### Code Standards

- `#![deny(unsafe_code)]` - No unsafe in public API
- `#![warn(missing_docs)]` - Document all public items
- Pure logic goes in `math/` module for testability
- All changes must maintain test coverage

## License

Licensed under either of:

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or http://www.apache.org/licenses/LICENSE-2.0)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or http://opensource.org/licenses/MIT)

at your option.

## Acknowledgments

Lumina builds on the excellent work of:
- [wgpu](https://github.com/gfx-rs/wgpu) - Safe, portable graphics
- [winit](https://github.com/rust-windowing/winit) - Cross-platform windowing
- [taffy](https://github.com/DioxusLabs/taffy) - Flexbox/Grid layout
- [cosmic-text](https://github.com/pop-os/cosmic-text) - Text rendering
- [accesskit](https://github.com/AccessKit/accesskit) - Accessibility
