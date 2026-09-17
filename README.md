# Lumina

**Type-safe rendering infrastructure for Rust.**

[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](LICENSE)
[![Rust Version](https://img.shields.io/badge/rust-1.94%2B-orange.svg)](https://www.rust-lang.org/)

---

Most software today ships a web browser to draw its interface. Slack, Discord, VS Code, Spotify, every game launcher — underneath, it's Chromium rendering HTML. Not because a browser engine is the right tool for a settings panel or a chat window, but because the native alternatives failed. Qt is massive and GPL-encumbered. GTK is Linux-centric. Win32 and Cocoa are platform-locked. The path of least resistance became embedding a 200MB browser runtime to put some buttons on screen.

This happened because the hardest part of UI — GPU rendering, text shaping, visual effects, accessibility — was never properly solved as shared infrastructure. Every toolkit, every framework, every platform rebuilt these problems from scratch. The rendering layer that everyone needs was the layer nobody could reuse.

Lumina is that missing layer. A GPU-accelerated compositor where the rendering is correct, the text is native, the effects are real, the accessibility works, and the output is deterministic across every platform — so frameworks and applications can stop embedding browsers and start building native UI again.

| Property | What it means |
|----------|---------------|
| **`#![deny(unsafe_code)]`** | Safe Rust public API. The compositor you build on is memory-safe by construction. |
| **Deterministic output** | Same state produces the same pixels on Linux, macOS, Windows, and WebAssembly. No platform-specific rendering paths. |
| **Zero-copy GPU pipeline** | Instances go to the GPU as written — a pointer cast, not serialization. 50K shapes well inside a 60fps frame on the instance API; see [Why Lumina Is Fast](#why-lumina-is-fast) for what the styled API costs on top. |
| **Accessibility built in** | AccessKit on desktop, ARIA on web. Not a checkbox — structural. |
| **Linux-first** | Vulkan is the primary target. SteamOS, Wayland, real hardware — not an afterthought. |
| **Web first-class** | WebGPU is a first-class target. Same code, same quality, same pixels in the browser. |

### Standing on shoulders

The Rust UI ecosystem has produced remarkable work. Projects like Iced, egui, Slint, Floem, Dioxus, and Tauri have pushed the boundaries of what's possible, each solving real problems for real users. Lumina exists because of their work — and because the rendering layer they all need doesn't have to be built separately each time.

### Design philosophy

**Lumina is infrastructure. It should disappear.**

When you build on Lumina, UI rendering becomes a solved problem. You don't debug compositor issues. You don't chase rendering glitches. You don't wait for platform support. You build your application.

```
┌─────────────────────────────────────────────────────────────┐
│                     Your Application                        │
├─────────────────────────────────────────────────────────────┤
│          UI Framework (Dioxus, Iced, custom, etc.)          │
├─────────────────────────────────────────────────────────────┤
│                         LUMINA                              │
│  ┌─────────┐ ┌─────────┐ ┌─────────┐ ┌─────────┐ ┌───────┐  │
│  │Rendering│ │  Text   │ │ Layout  │ │  A11y   │ │Effects│  │
│  │  (SDF)  │ │(cosmic) │ │ (taffy) │ │(acckit) │ │(blur) │  │
│  └─────────┘ └─────────┘ └─────────┘ └─────────┘ └───────┘  │
├─────────────────────────────────────────────────────────────┤
│                    wgpu (Vulkan/Metal/DX12/WebGPU)          │
└─────────────────────────────────────────────────────────────┘
```

## Features

### Visual Quality That Matches macOS

- **Real-time background blur** with multi-pass Gaussian
- **High-quality soft shadows** using a 32-tap Vogel Disk blur for smooth, Gaussian-like falloff
- **Per-corner radius** for asymmetric rounded rectangles
- **HDR support** for OLED and wide-gamut displays
- **120fps+ rendering** with proper frame pacing

### Linux as a First-Class Platform

Lumina targets Linux/Vulkan as its *primary* platform:

- **SteamOS/Steam Deck optimized** — efficient GPU usage for battery life, consistent frame times
- **Occlusion-aware, zero-power idle** — the frame pacer sleeps the event loop when nothing changed and stops rendering entirely while the window is hidden, on macOS/Wayland/Windows alike; a static UI draws no frames, an animation resumes in place after being covered
- **Wayland-ready architecture** — no X11 assumptions baked in
- **DRM/KMS without a display server** for embedded and kiosk deployments: GPU-rendered frames presented by copy, evdev touch/mouse/keyboard into the view tree (builds and passes its tests as of September 2026; not yet verified on a device)
- **Tested on real Linux hardware**, not just CI containers

### Consistent Visual Effects Everywhere

macOS has beautiful materials—frosted glass, vibrancy, layered translucency that adapts to content. Why don't Windows and Linux have the same thing?

It's not patents. The techniques are well-understood. It's not capability—modern GPUs can handle it easily. The challenge is structural:

**Apple controls everything.** Hardware, OS, compositor, frameworks, and most apps. When they shipped vibrancy in 2014, they could mandate Metal-capable GPUs, optimize for specific hardware, and update every first-party app simultaneously. They treat visual polish as a product differentiator worth significant GPU budget.

**Windows has improved** (Acrylic, Mica), but APIs have changed across Vista → 7 → 10 → 11. Apps need version-specific code paths, so many just don't bother.

**Linux has no standard.** Wayland deliberately doesn't specify visual effects. KWin, Mutter, Sway, and every wlroots-based compositor each do their own thing—or nothing at all. There's no `NSVisualEffectView` equivalent that "just works" across the ecosystem.

This isn't anyone's fault. It's the natural result of open, decentralized systems optimizing for different goals: compatibility, flexibility, battery life, running on everything from Raspberry Pis to supercomputers.

**But it doesn't have to stay this way.**

Lumina takes a different approach: we don't ask the compositor for effects. We do them ourselves.

| Layer | What Lumina Uses |
|-------|------------------|
| Windowing | **winit** — abstracts Wayland, X11, Win32, Cocoa |
| Rendering | **wgpu** — Vulkan on Linux, Metal on macOS, DX12 on Windows |
| Effects | **Our own compositor** — blur, backdrop, shadows, materials |
| Direct mode | **DRM/KMS** — bypass the compositor entirely for kiosks/embedded |

The result: your app gets the same sophisticated visual effects whether the user runs KWin, Mutter, Sway, Windows 10, Windows 11, or macOS. No compositor cooperation required. No platform-specific code paths. No "works on my machine."

Traditional apps can't blur content *outside* their window without compositor support—that's still true. But for everything *inside* your app—frosted sidebars, blurred modals, material surfaces, layered glass effects—Lumina handles it all, everywhere.

This is the foundation. **[lumina-ui](https://github.com/lumina-rs/lumina-ui)** builds on top with widgets that use these effects to create native-feeling interfaces across all platforms.

### Developer Ergonomics

```rust
use lumina::{View, Style, Color, Shape, TriangleDirection};

// Declarative, type-safe, zero-magic
let card = View::new()
    .style(
        Style::new()
            .background(Color::from_hex(0x1a1a2e).with_alpha(0.9))
            .corner_radius(16.0)
            .backdrop(24.0)  // Real background blur
            .shadow(20.0, Color::BLACK.with_alpha(0.4), [0.0, 8.0])
            .padding(24.0),
    );

// Shape primitives for icons, indicators, decorations
let dropdown_indicator = View::new()
    .style(
        Style::new()
            .shape(Shape::triangle(TriangleDirection::Down))
            .background(Color::GRAY)
            .size(12.0, 8.0),
    );

let status_dot = View::new()
    .style(
        Style::new()
            .shape(Shape::Ellipse)  // Circle when width == height
            .background(Color::GREEN)
            .size(8.0, 8.0),
    );
```

**What you get:**
- 100% safe Rust public API (`#![deny(unsafe_code)]`)
- Fluent builder patterns—no macro magic, full IDE support
- Spring-based animations that feel organic and are interruptible
- Reactive state management with `Signal`, `Effect`, `Computed`
- Every operation succeeds or returns a clear, actionable error

### Text Editing That Disappears

Custom text fields are where UI toolkits go to die. Platform-specific shortcuts, IME composition for CJK languages, screen reader announcements, undo grouping that feels right—each one is a rabbit hole that can consume months.

Lumina handles all of it. Cmd+Backspace deletes to line start on macOS; Ctrl+Backspace deletes the previous word on Linux. Japanese IME shows proper preedit underlines. Screen readers announce "selected: hello world" when you shift-select. Undo groups consecutive typing but breaks on punctuation and pauses.

You get native text behavior on every platform without writing platform-specific code. The text system disappears—which is exactly what good infrastructure should do.

### Future-Proof Architecture

- **Signed Distance Fields (SDFs)** for infinite resolution scaling
- **Ray tracing compatible** shader design for next-gen GPU features
- **Decoupled simulation/render loops** — physics at 240Hz, rendering at display refresh
- **State interpolation** for buttery animations without frame-rate coupling

### Accessibility Built In

Not an afterthought. Not a checkbox. Real accessibility:

- **AccessKit integration** on desktop (Windows, macOS, Linux)
- **ARIA bridge** on web with semantic HTML generation
- **Screen reader tested** with NVDA, VoiceOver, Orca
- **Controller-friendly patterns** for Steam Deck and gamepad users

## Platform Support

| Platform | Backend | Status |
|----------|---------|--------|
| **Linux/SteamOS** | Vulkan | **Primary target** |
| **Web** | **WebGPU** | **First-class target** |
| Windows | DX12/Vulkan | Supported |
| macOS | Metal | Supported |
| iOS | Metal | Planned |
| Android | Vulkan | Planned |
| RISC-V Linux | Vulkan/GL | Experimental — [see plan](docs/RISC_V_SUPPORT.md) |

## Quick Start

```toml
[dependencies]
lumina-engine = "0.1"   # the library is still `use lumina::…`
```

```rust
use lumina::{Compositor, Renderer, QuadInstance, Color};

fn main() {
    // Initialize renderer (auto-detects best backend)
    let renderer = Renderer::new(&window).unwrap();
    let mut compositor = Compositor::new(&renderer);

    // Build your quads
    let quads = vec![
        QuadInstance::new()
            .position(100.0, 100.0)
            .size(300.0, 200.0)
            .color(Color::from_hex(0x6366f1))
            .corner_radius_all(12.0)
            .shadow(16.0, Color::BLACK.with_alpha(0.3), [0.0, 4.0]),
    ];

    // Render (handles HiDPI, damage tracking, everything)
    compositor.render(&quads, &text_instances);
}
```

### Backdrop Blur Effect Example

```rust
// macOS-style frosted panel with backdrop blur
let frosted_panel = View::new()
    .style(
        Style::new()
            .background(Color::WHITE.with_alpha(0.1))
            .backdrop(32.0)  // 32px blur radius
            .corner_radius(20.0)
            .border(1.0, Color::WHITE.with_alpha(0.2))
            .shadow(24.0, Color::BLACK.with_alpha(0.2), [0.0, 10.0]),
    );
```

### Stylized Rendering

Go beyond clean rectangles when your design calls for it:

```rust
// Skewed menu item (racing game UI, action titles)
let menu_item = View::new()
    .with_style(|s| s
        .background(Color::from_linear_rgb(0.9, 0.1, 0.2))
        .skew(0.3)
        .corner_radius(4.0)
        .shadow(8.0, Color::BLACK.with_alpha(0.5), [4.0, 4.0]));

// Hand-painted edges (RPG, artistic applications)
let parchment = View::new()
    .with_style(|s| s
        .background(Color::from_linear_rgb(0.95, 0.9, 0.8))
        .wobbly_edges(1.5)
        .grunge_texture(TextureId(1), 0.4));
```

## Architecture

Lumina is a **compositor**, not a widget toolkit. It handles the rendering layer so frameworks like Dioxus, Iced, or your custom solution can focus on component logic.

### Lumina vs lumina-ui

Lumina focuses on rendering infrastructure. For the declarative UI framework with ready-to-use widgets, see the companion crate **[lumina-ui](https://github.com/lumina-rs/lumina-ui)**.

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

**Rule of thumb:** If it's about *how* pixels get to the screen, it's Lumina. If it's about *what* the user interacts with, it's lumina-ui.

### Module Structure

| Module | Purpose | Tests Without GPU? |
|--------|---------|-------------------|
| `api/` | Public types (View, Style, Color, Signal) | Yes |
| `math/` | Pure algorithms (blur, spring physics) | Yes |
| `engine/` | Simulation loop, interpolation, damage tracking | Yes |
| `layout/` | Taffy Flexbox/Grid integration | Yes |
| `text/` | cosmic-text typography | Partial |
| `backend/` | wgpu pipelines and shaders | No |
| `compositor/` | Multi-pass render orchestration | No |
| `a11y/` | AccessKit + ARIA bridge | Platform-specific |
| `web/` | WASM/Browser integration | wasm32 only |

### Why Lumina Is Fast

Most UI frameworks hit a wall around a few hundred elements. Lumina is built so the hot path is a memcpy, and it is honest about what sits in front of that memcpy.

#### Two ways in

```
Instance API   Rust [QuadInstance] ──► style split ──► GPU buffer ──► shader
                     (168 bytes)        (68 + 128 B)    (pointer cast)

Styled API     Rust [Quad + Style] ──► to_instance ──► same path as above
                     (2.3 KB)          (materials,
                                        ~270 ns each)
```

- **`QuadInstance`** is what the GPU reads, less a per-frame split into a 68-byte geometry row and a 128-byte appearance row that identical-looking quads share. Uploading it is a `bytemuck` cast of the whole slice. This is the path for anything that draws tens of thousands of shapes a frame: a plot, a particle overlay, a HUD over a game.
- **`Quad`** carries a full `Style` — borders, shadows, gradients, shape — and the compositor converts it every frame, registering materials as it goes. It costs a few hundred nanoseconds per quad on top of the instance path. A `ViewTree` app pays this per *visible* quad, which for a real screen is hundreds, not tens of thousands.

Both numbers come from the same benchmark. Run it on your hardware; the table below is one machine on one day.

#### Measured

`cargo run --release --example benchmark -- <count> [quads|instances]`, measured September 2026 on one desktop GPU (an RTX 5090) at 3840×2160 with Mailbox presentation, every frame regenerating its shapes from the clock. Frame time is wall-clock per frame including the caller's own animation work. The shape of the table is the point — the two paths, and where each one bends — not the exact milliseconds, which are one card on one day.

| Shapes | Instance API | Styled API |
|-------:|-------------:|-----------:|
| 10,000 | 2.5 ms (408 fps) | 6.7 ms (149 fps) |
| 30,000 | — | 13.2 ms (76 fps) |
| 50,000 | 4.8 ms (207 fps) | 23.6 ms (42 fps) |
| 100,000 | 31.9 ms (31 fps) | — |

The instance path is CPU-light and GPU-light: 50k instances fit inside a 120 Hz frame with room to spare, and the step to 100k is the instance buffer's capacity, not a gradual slope. The styled path is CPU-bound in the conversion; it holds 60 fps past 30k styled quads on this machine, and that is the number to design against if every element carries a border or shadow. A dogfood screen — the image viewer, the glass workshop — pushes under two hundred quads a frame, where the conversion is microseconds.

#### What this enables

| Use case | Frame budget | Which API | Why it fits |
|----------|--------------|-----------|-------------|
| **Trading dashboard**, thousands of live cells | 16.6 ms at 60 Hz | Styled, via `ViewTree` | Thousands of `Quad`s convert in about a millisecond; the rest of the frame is yours |
| **Data visualisation**, 50k+ points | 8.3 ms at 120 Hz | Instance | 50k instances render in well under the budget, leaving room for the app's own physics |
| **Game HUD** over a 3D engine | 4.2 ms at 240 Hz | Instance | A HUD is hundreds of instances; the compositor's fixed cost is the only thing you pay |
| **Embedded kiosk** | 16.6 ms at 60 Hz | Styled | Single draw call and no per-element allocation matter more than raw count on a small GPU |

#### Technical targets

| Metric | Target | Verified by |
|--------|--------|-------------|
| Instance throughput | 50,000 at 120 fps | `benchmark 50000 instances` |
| Styled-quad throughput | 30,000 at 60 fps | `benchmark 30000 quads` |
| Frame render time | <4 ms (60 Hz), <2 ms (120 Hz) at dogfood counts | Built-in frame timing |
| Input-to-pixel latency | <8 ms | Direct surface rendering |
| Full-screen blur (1080p) | <2 ms | Dual-filter downsampling |
| Hot path allocations | Zero | No GC pauses, predictable timing |

## Competitive Advantages

Lumina isn't just another rendering library. Here's how we compare across categories:

### vs. Platform Compositors (Core Animation, DirectComposition, Wayland)

| Feature | Lumina | Platform Native |
|---------|--------|-----------------|
| Cross-platform | ✅ Same code everywhere | ❌ Per-OS implementation |
| Texture arrays | ✅ Single bind for 256+ textures | ❌ Not exposed |
| Explicit control | ✅ You own the GPU context | ⚠️ Hidden IPC, OS scheduling |
| Compressed formats | ✅ BC/ASTC/ETC2 | ⚠️ Platform-dependent |

### vs. Game Engines (Unity, Unreal, Godot, Bevy)

| Feature | Lumina | Game Engines |
|---------|--------|--------------|
| Binary size | ✅ ~2MB | ❌ 50-100MB+ |
| Compile time | ✅ Incremental Rust | ❌ Minutes to hours |
| UI focus | ✅ Built for compositors | ⚠️ 3D-first, UI bolted on |
| Library vs Framework | ✅ Use what you need | ❌ All or nothing |

### vs. UI Frameworks (Qt, GTK, Electron, egui, iced)

| Feature | Lumina | UI Frameworks |
|---------|--------|---------------|
| Direct GPU | ✅ Native wgpu access | ⚠️ Abstraction layers |
| Memory control | ✅ Explicit lifecycle | ⚠️ Implicit/GC |
| Embeddable | ✅ Use inside any framework | ⚠️ Usually top-level only |
| Runtime deps | ✅ None | ❌ Qt/GLib/Chromium/etc |

### vs. Graphics Libraries (Skia, Cairo, NanoVG, vello)

| Feature | Lumina | Graphics Libs |
|---------|--------|---------------|
| Pure Rust | ✅ No C/C++ deps | ❌ C/C++ core |
| SDF native | ✅ Shapes are SDFs | ⚠️ Path tessellation |
| Compositor-aware | ✅ Built for layers | ⚠️ Drawing primitives |
| Build complexity | ✅ `cargo build` | ❌ cmake, bindgen, etc |

### Unique to Lumina

Features you won't find elsewhere:

| Feature | What It Enables |
|---------|-----------------|
| **TextureArray** | Render 256+ different textures with ONE bind group switch—games need this for icons/tiles |
| **StreamingTexture** | Double-buffered 4K textures at 144Hz without stalls—critical for video/camera feeds |
| **TextureStagingBuffer** | Non-blocking texture uploads—load in background, copy on GPU timeline |
| **Unified blur pipeline** | Same Gaussian blur API works on NVIDIA, AMD, Intel, Apple Silicon, and WebGPU |
| **SDF shapes + textures** | Combine crisp vector shapes with texture blending in one draw call |
| **GPU pass profiling** | Per-pass GPU timestamps as an app-facing API—no other Rust UI framework exposes this |
| **Agent-drivable devtools** | MCP server: AI agents launch, inspect, drive, and screenshot your app for automated visual QA |

### Planned Exclusive Features

Advanced capabilities we're working on that others don't have:

| Feature | Use Case |
|---------|----------|
| **GPU mipmap generation** | 10x faster than CPU—regenerate mipmaps for dynamic textures every frame |
| **Runtime atlas packing** | Auto-consolidate small textures to reduce draw calls at runtime |
| **Priority texture streaming** | Load visible textures first, defer offscreen—like game engines but for UI |
| **HDR texture pipeline** | 16-bit float textures with tone mapping for HDR displays |
| **Sparse virtual textures** | 100K×100K images loading only visible tiles—for maps, zoomable UIs |

## Roadmap

| Phase | Description | Status |
|-------|-------------|--------|
| Phase 1 | Visual Core (SDF Renderer) | ✅ Complete |
| Phase 2 | Compositor (Blur & Effects) | ✅ Complete |
| Phase 3 | Text & Layout Integration | ✅ Complete |
| Phase 4 | Developer API | ✅ Complete |
| Phase 5 | Production Readiness | ✅ Complete |
| Phase 6 | High-Refresh Engine | ✅ Complete |
| Phase 7 | API Ergonomics | 🔄 In Progress |
| Phase 8 | WASM/Web Platform | ✅ Complete |
| Phase 8.5 | IME & International Input | ✅ Complete |
| Phase 9 | DRM/KMS (Embedded/Kiosk) | 🔶 Builds and tested; on-device verification pending |
| Phase 10 | Desktop Integration | ✅ Complete |
| Phase 11 | Developer Tooling | 🔄 In Progress |
| Phase 12 | Game Engine Integration | Planned |
| Phase 13 | Embedded Optimization | Planned |

### What's Complete

- **SDF renderer** with stylized effects (skew, rotation, distortion, textures)
- **Shape primitives** — ellipse, triangle, polygon, star, line, callout shapes with SDF rendering
- **Multi-pass compositor** with real-time blur and backdrop effects
- **Text rendering** with cosmic-text (shaping, ligatures, emoji)
- **Flexbox/Grid layout** via Taffy
- **Reactive state** — Signal/Effect/Computed with automatic dependency tracking
- **Spring physics** for natural, interruptible animations
- **Headless testing** with golden image comparison
- **Accessibility** via AccessKit (desktop) and ARIA (web)
- **WASM/Web** with TypeScript definitions and framework guides (React/Vue/Svelte)
- **DRM/KMS** direct rendering for embedded and kiosk (Linux)
- **Desktop integration** — file dialogs, system tray, menus, clipboard, keyboard shortcuts
- **IME support** — ImeEvent, winit/web bridges, preedit styling for CJK and international input
- **GPU profiling** — per-pass GPU timestamps (wgpu-profiler), frame profiler with rolling p95 stats and in-engine overlay
- **Visual debugging** — F12 element inspector, z-index/layer/material/wireframe debug overlays, theme hot reload, animation timeline scrubber
- **Devtools protocol** — WebSocket server streaming widget trees, frame captures, and tracing spans; MCP server (`lumina-devtools`) lets AI agents launch, inspect, drive, and screenshot apps

### What's Next

- **Inspector redesign** — tree navigation and a rich panel in lumina-ui (today's inspector is single-element)
- **Hot reload beyond themes** — today only theme files reload live
- **Game engine integration** — Bevy overlay, shared wgpu context

## How Lumina Fits In

Lumina is a **compositor**, not a framework. It's designed to complement—not compete with—the excellent work happening across the Rust UI ecosystem:

| Project | What They Excel At | How Lumina Could Help |
|---------|-------------------|----------------------|
| **Iced** | Elm-inspired architecture, clean API | Could use Lumina for rendering effects |
| **egui** | Immediate mode simplicity, rapid prototyping | Could layer Lumina for advanced visuals |
| **Slint** | Declarative DSL, embedded focus | Could share compositor infrastructure |
| **Floem** | Fine-grained reactivity, editor-scale virtualization (powers Lapce) | Could share compositor infrastructure |
| **Dioxus** | React-like ergonomics, cross-platform | Could benefit from shared rendering |
| **Tauri** | Web tech integration, small binaries | Native rendering alternative to webview |

We're not trying to replace anyone's work. We're trying to solve the rendering problem well enough that framework authors can focus on what makes their projects unique.

## Getting Started

```bash
# Clone
git clone https://github.com/lumina-rs/lumina
cd lumina

# Build (requires Rust 1.94+)
cargo build

# Run tests
cargo test --lib                      # Quick: unit tests only
cargo test --features testing --lib   # Full: includes test harness
cargo test --features testing         # All: includes integration tests

# Golden image tests (GPU required)
cargo test --features testing -- --ignored           # Run golden tests
UPDATE_GOLDEN=1 cargo test --features testing -- --ignored  # Create/update baselines

# Run examples
cargo run --example hello_lumina     # Simplest getting-started example
cargo run --example backdrop_demo    # Backdrop blur effects
cargo run --example text_demo        # Typography
cargo run --example high_refresh_demo # 120fps+ physics
cargo run --release --example benchmark -- 50000 instances   # throughput on the instance API
cargo run --release --example benchmark -- 30000 quads       # throughput on the styled API
cargo run --example ime_demo         # IME international input
```

### Web Demo

```bash
cd examples/web_demo
trunk serve
# Open http://localhost:8080
```

## Contributing

Lumina is designed for community ownership. Clear module boundaries and strict feature gating enable independent work, and the project is structured for eventual foundation stewardship.

Bug reports and feature requests are welcome without a patch — open an [issue](https://github.com/lumina-rs/lumina/issues). See [CONTRIBUTING.md](CONTRIBUTING.md) for the full guide, including:

- **Feature gating discipline** — every dependency is `optional`, every module has a flag, and minimal builds must keep compiling. Users who don't opt in don't pay — not in binary size, not in compile time.
- **AI contributions** — welcome, with clear standards for documentation, code clarity, and golden image tests. The tool doesn't matter; the output quality does.
- **Platform vendor contributions** — the feature gate architecture lets organizations like Apple, Google, KDE, or System76 contribute platform-specific features (frame pacing, color extraction, display server backends) independently and maintain them on their own timeline, without affecting other users or requiring universal consensus.

### Quick Reference

- `#![deny(unsafe_code)]` in public API
- `#![warn(missing_docs)]` for all public items
- Pure logic in `math/` for GPU-free testing
- All changes must maintain test coverage
- Visual changes require golden image tests

## Security

Lumina's architecture eliminates entire vulnerability classes by design:

- **`#![deny(unsafe_code)]`** enforced crate-wide, with no exceptions
- **No panics in production code** — `Result` and `Option` everywhere, enforced by audit (see `docs/PANIC_AUDIT.md`)
- **Dependencies scanned** with `cargo-deny` (advisories, licenses, bans) and `cargo-audit` (RustSec CVE database)
- **Bounded GPU buffers** with compile-time size limits — no unbounded allocations in the render hot path
- **No C dependencies in core** — no bindgen, no FFI surface area to audit
- **No browser engine** — XSS, CSRF, clickjacking, prototype pollution, and DOM-based attacks are structurally impossible

For the full security posture and ongoing hardening work, see `docs/analyses/SECURITY_AUDIT.md`.

Found a security issue? Please report it privately via GitHub Security Advisories on the repository.

## Dependencies

| Crate | Why |
|-------|-----|
| `wgpu` | Portable GPU abstraction (Vulkan/Metal/DX12/WebGPU) |
| `winit` | Cross-platform windowing |
| `taffy` | Pure Rust Flexbox/Grid (used by Bevy) |
| `cosmic-text` | Text shaping from System76 |
| `accesskit` | Native accessibility |
| `glam` | SIMD math (Bevy ecosystem) |
| `bytemuck` | Zero-cost buffer casting |
| `image` | PNG decoding |
| `rfd` | Native file dialogs (optional, `desktop` feature) |
| `tray-icon` | System tray (optional, `desktop` feature) |
| `muda` | Native menus (optional, `desktop` feature) |
| `arboard` | Clipboard (optional, `desktop` feature) |

No C dependencies in the core. No cmake. No pkg-config nightmares.

## AI built, human stewarded

Lumina is written with AI, and stewarded by a person. Direction, architecture,
review, and the decision to merge anything are human, and someone who can say
why the code is there answers for it when it turns out to be wrong.

That is said here rather than left to be inferred from the commit history.
Judge it the way you would judge any dependency you are thinking of taking on:
read the source, run the tests, point it at the thing you actually need to
build. Where it falls short, [open an issue](https://github.com/lumina-rs/lumina/issues)
and it gets fixed.

## License

Licensed under either of

- Apache License, Version 2.0 ([LICENSE-APACHE](LICENSE-APACHE) or
  <http://www.apache.org/licenses/LICENSE-2.0>)
- MIT license ([LICENSE-MIT](LICENSE-MIT) or
  <http://opensource.org/licenses/MIT>)

at your option.

### Contribution

Unless you explicitly state otherwise, any contribution intentionally submitted
for inclusion in the work by you, as defined in the Apache-2.0 license, shall be
dual licensed as above, without any additional terms or conditions.

## The Vision

Software shouldn't need a web browser to draw its interface. The industry settled for Electron and CEF because the native rendering layer was never solved well enough to share. Lumina is that solution — type-safe rendering infrastructure that makes native UI viable on every platform again.

Linux users, in particular, have long deserved better. The platform that championed open source and developer freedom shouldn't have to settle for second-class visual tooling. With projects like COSMIC proving what's possible, and the broader Rust UI community pushing forward every day, the pieces are coming together.

Lumina is our contribution — focused on getting the hard parts right so others can build amazing things on top.

---

*Native rendering infrastructure. No browser required. From state to pixel, the compiler has your back.*
