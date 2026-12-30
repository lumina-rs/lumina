# Lumina

**Type-safe rendering infrastructure for Rust.**

[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](LICENSE-MIT)
[![Rust Version](https://img.shields.io/badge/rust-1.96%2B-orange.svg)](https://www.rust-lang.org/)

---

Most software today ships a web browser to draw its interface. Slack, Discord, VS Code, Spotify, every game launcher — underneath, it's Chromium rendering HTML. Not because a browser engine is the right tool for a settings panel or a chat window, but because the native alternatives failed. Qt is massive and GPL-encumbered. GTK is Linux-centric. Win32 and Cocoa are platform-locked. The path of least resistance became embedding a 200MB browser runtime to put some buttons on screen.

The hardest parts of UI — GPU rendering, text shaping, visual effects, accessibility — were never solved as shared infrastructure, so every toolkit solved them again on its own.

Lumina is that layer: a GPU-accelerated compositor with deterministic output on every platform, so frameworks and applications can stop embedding browsers.

| Property | What it means |
|----------|---------------|
| **`unsafe_code = "forbid"`** | Enforced by the compiler across `lumina-engine` on every target; unavoidable OS FFI lives in small, zero-`unsafe fn` platform bridge crates. |
| **Consistent GPU pipeline** | One compositor and shader pipeline across Linux, macOS, Windows, and WebAssembly (system fonts and macOS small-size hinting follow platform conventions). |
| **Zero-copy GPU pipeline** | Instances go to the GPU as written — a `bytemuck` cast, not serialization. 50K shapes well inside a 120 Hz frame on the instance API; see [Why Lumina Is Fast](#why-lumina-is-fast) for what the styled API costs on top. |
| **Accessibility built in** | AccessKit on desktop, ARIA on web. Not a checkbox — structural. |
| **Linux-first** | Vulkan is the primary target. SteamOS, Wayland, real hardware — not an afterthought. |
| **Web first-class** | WebGPU is a first-class target. Same shaders and layout in the browser. |

### Design philosophy

**Lumina is infrastructure. It should disappear.**

Build on it and rendering stops being your problem. You build your application.

```
┌─────────────────────────────────────────────────────────────┐
│                     Your Application                        │
├─────────────────────────────────────────────────────────────┤
│          UI Framework (Dioxus, Iced, custom, etc.)          │
├─────────────────────────────────────────────────────────────┤
│                         LUMINA                              │
│  ┌─────────┐ ┌─────────┐ ┌─────────┐ ┌─────────┐ ┌───────┐  │
│  │Rendering│ │  Text   │ │ Layout  │ │  A11y   │ │Effects│  │
│  │  (SDF)  │ │(parley) │ │ (taffy) │ │(acckit) │ │(blur) │  │
│  └─────────┘ └─────────┘ └─────────┘ └─────────┘ └───────┘  │
├─────────────────────────────────────────────────────────────┤
│                    wgpu (Vulkan/Metal/DX12/WebGPU)          │
└─────────────────────────────────────────────────────────────┘
```

## Features

### Compositor-Level Visual Effects

- **Real-time background blur** with multi-pass Gaussian
- **High-quality soft shadows** using a 32-tap Vogel Disk blur for smooth, Gaussian-like falloff
- **Per-corner radius** for asymmetric rounded rectangles
- **Arbitrary-vertex GPU polygons, analytical polylines & GPU vector paths** (`Shape::polygon`, `Shape::Polyline`, `Shape::Path` / `VectorPath`) evaluated directly in the fragment shader — multi-contour `NonZero`/`EvenOdd` curved fills, uniform-px curved strokes with dashes, and zero-dependency SVG `d="..."` parsing for `clip-path: path(...)` and curved glass backdrops
- **Full CSS `mix-blend-mode` parity + `Additive`** (`BlendMode`): all 16 W3C Compositing & Blending Level 1 separable and non-separable HSL modes plus `Additive`, with zero-copy hardware fast paths and bounded backdrop-copy batching across every render path
- **Texture-based alpha & luminance masks** (`Style::texture_mask_config`, `View::texture_mask_image_config`): mask entire view subtrees (backgrounds, images, gradients, borders, backdrop blur, text, and child views) with any `TextureId` or declarative raster image bytes, supporting `MaskFit::{Fill, Cover, Contain, None}`, `MaskMode::{Alpha, Luminance}` (CSS Masking Level 1 Rec. 709), `offset`, `invert`, soft linear-alpha mask blur (`0–64 px`), silhouette-accurate `Filter::DropShadow` ordering, and live/animated texture invalidation
- **Animated raster textures & procedural sequences** (`LoopMode`, `View::{image_playing, image_loop_mode}`, `TextureManager::create_animated_rgba`): off-thread GIF, APNG, and animated WebP decoding with per-view playback isolation, `prefers-reduced-motion` support, and `WaitUntil` frame pacing
- **Transparent window compositing** (`RendererConfig::transparent`, `AppLoop::transparent`) with premultiplied alpha negotiation across Metal, Wayland, X11, and WebGPU
- **Host-embedded rendering & shared GPU resources** (`PlatformBackend`, `Renderer::with_platform_backend`, `SharedGpuResources`, `CompositorBuilder::shared`): embed Lumina inside game engines, DAW plugins (VST3/CLAP), or custom `raw-window-handle` hosts with cursor, IME, resize negotiation, and redraw wakeups, and share compiled pipelines, glyph atlases, and baseline font databases across N compositors on one `wgpu::Device`
- **Display P3 wide-gamut SDR & HDR support** (`ColorGamut::DisplayP3`, `Color::display_p3`, `RendererConfig::with_color_gamut`, `AppLoop::color_gamut`, plus the optional `hdr` feature): opt-in Display P3 swapchain negotiation across Metal (10-bit `Rgb10a2Unorm` when opaque, 8-bit sRGB when transparent), Vulkan/Wayland, WebGPU (`"display-p3"`), and DX12 (P3-clamped scRGB) without enabling `hdr`, keeping existing sRGB colors and images color-accurate via an `Rgba16Float` linear extended-sRGB intermediate and gamut-resolve pass
- **Pure-Rust, zero-GPU vector PDF 1.7 export (`pdf` feature)** (`lumina::pdf`, `PdfDocument`, `PdfExportOptions`, `export_view`, `export_view_tree`, `write_view_tree_to_pdf`): walks laid-out `ViewTree`s directly on the CPU across desktop, mobile, headless CI, and `wasm32` into compressed vector PDFs — supporting all seven Lumina shapes, linear/radial gradients, per-edge borders, clip paths, inline raster/SVG images, multi-page composition & automatic vertical pagination, and `swash`-extracted vector glyph outlines with an optional searchable (`3 Tr`) text layer
- **120fps+ rendering** with proper frame pacing

### Linux as a First-Class Platform

Lumina targets Linux/Vulkan as its *primary* platform:

- **SteamOS/Steam Deck optimized** — efficient GPU usage for battery life, consistent frame times
- **Occlusion-aware, zero-power idle** — the frame pacer sleeps the event loop when nothing changed and stops rendering entirely while the window is hidden, on macOS/Wayland/Windows alike; a static UI draws no frames, an animation resumes in place after being covered
- **Wayland-ready architecture** — no X11 assumptions baked in
- **DRM/KMS without a display server** for embedded and kiosk deployments: GPU-rendered frames presented by copy, evdev touch/mouse/keyboard into the view tree (builds and passes its tests as of September 2026; not yet verified on a device)
- **Tested on real Linux hardware**, not just CI containers

### Consistent Visual Effects Everywhere

Frosted glass, adaptive vibrancy, and layered translucency are standard in modern OS compositors, yet cross-platform desktop apps rarely get them consistently.

It's not patents. The techniques are well-understood. It's not capability—modern GPUs can handle it easily. The challenge is structural:

**Tightly integrated platforms** control hardware, OS, compositor, and UI frameworks together, so first-party apps can rely on system backdrop services out of the box.

**Windows** offers Acrylic and Mica, but the APIs have evolved across releases, so apps often need version-specific code paths.

**Linux** has no single standard: Wayland deliberately leaves visual effects up to individual compositors—KWin, Mutter, Sway, and wlroots compositors each handle blur differently or not at all.

This isn't anyone's fault. It's the natural result of open, decentralized systems optimizing for different goals: compatibility, flexibility, battery life, and wide hardware support.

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
use lumina::{View, Style, Color, Radius, Shape, Space, TriangleDirection};

// Declarative, type-safe, zero-magic
let card = View::new()
    .style(
        Style::new()
            .background(Color::hex(0x1a1a2e).with_alpha(0.9))
            .corner_radius(Radius::Xl)
            .backdrop(24.0)  // Real background blur
            .shadow(20.0, Color::BLACK.with_alpha(0.4), [0.0, 8.0])
            .padding(Space::Xl),
    );

// Shape primitives for icons, indicators, decorations
let dropdown_indicator = View::new()
    .style(
        Style::new()
            .shape(Shape::triangle(TriangleDirection::Down))
            .background(Color::hex(0x888894))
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
- Safe Rust in `lumina-engine` (`unsafe_code = "forbid"` in `Cargo.toml`; unavoidable OS FFI isolated in small platform bridge crates)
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
- **Exact closed-form springs** — interruptible damped springs that trace the same curve at any refresh rate, paired with a 240Hz fixed-timestep simulation loop for scroll and physics state interpolation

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
| iOS | Metal | Experimental (Simulator-verified: Metal, touch, IME, insets, system fonts) |
| Android | Vulkan | Experimental (Pixel 9 Pro & Emulator verified: Vulkan, touch, IME, insets, system fonts) |
| RISC-V Linux | Vulkan/GL | Experimental — [see plan](https://github.com/lumina-rs/lumina/blob/main/docs/analyses/RISC_V_SUPPORT.md) |

## Quick Start

```toml
[dependencies]
lumina-engine = "0.3"   # imported in Rust as `use lumina::…`
```

```rust
use lumina::app_loop::{App, AppLoop, FrameCx};
use lumina::backend::RenderError;
use lumina::{Color, Radius, Space, Style, TextTier, View, ViewTree};

struct HelloApp {
    tree: Option<ViewTree>,
}

impl App for HelloApp {
    fn on_ready(&mut self, renderer: &mut lumina::Renderer) -> Result<(), RenderError> {
        let (width, height) = renderer.size();
        let root = View::new()
            .style(
                Style::new()
                    .background(Color::hex(0x18181f))
                    .padding(Space::Xl)
                    .size(width, height),
            )
            .children([
                View::new()
                    .style(
                        Style::new()
                            .background(Color::hex(0x6366f1))
                            .corner_radius(Radius::Lg)
                            .shadow(16.0, Color::BLACK.with_alpha(0.3), [0.0, 4.0])
                            .padding(Space::Lg),
                    )
                    .text("Hello, Lumina")
                    .text_tier(TextTier::Title)
                    .text_color(Color::WHITE),
            ]);
        let mut tree = ViewTree::new(root);
        tree.compute_layout(width, height);
        self.tree = Some(tree);
        Ok(())
    }

    fn render(&mut self, frame: &mut FrameCx) -> Result<(), RenderError> {
        if let Some(tree) = &mut self.tree {
            frame
                .renderer
                .frame(wgpu::Color::BLACK, frame.time)?
                .animated_view_tree(tree)
                .present()?;
        }
        Ok(())
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    AppLoop::new("Hello Lumina")
        .size(640, 400)
        .run(HelloApp { tree: None })?;
    Ok(())
}
```

For the lower-level instanced path (`QuadInstance::new().at(x, y).size(w, h).color(Color::hex(0x6366f1)).corner_radius(12.0)`), see the `instances` mode in `examples/performance/benchmark.rs`, and for the high-level `Quad` path, see `examples/basics/hello_lumina.rs`. For a full interactive screen with hover/press states and design tokens, see `examples/basics/starter.rs`.

### Backdrop Blur Effect Example

```rust
// Frosted panel with backdrop blur
let frosted_panel = View::new()
    .style(
        Style::new()
            .background(Color::WHITE.with_alpha(0.1))
            .backdrop(32.0)  // 32px blur radius
            .corner_radius(Radius::Xl)
            .border(1.0, Color::WHITE.with_alpha(0.2))
            .shadow(24.0, Color::BLACK.with_alpha(0.2), [0.0, 10.0]),
    );
```

### Stylized Rendering

Go beyond clean rectangles when your design calls for it:

```rust
use lumina::{Color, Radius, TextureId, View};

// Skewed menu item (racing game UI, action titles)
let menu_item = View::new()
    .with_style(|s| s
        .background(Color::linear_rgb(0.9, 0.1, 0.2))
        .skew(0.3)
        .corner_radius(Radius::Sm)
        .shadow(8.0, Color::BLACK.with_alpha(0.5), [4.0, 4.0]));

// Hand-painted edges (RPG, artistic applications)
let parchment = View::new()
    .with_style(|s| s
        .background(Color::linear_rgb(0.95, 0.9, 0.8))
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
| Backdrop blur, shadows, effects | Widget themes: what a button, a menu, a panel looks like |
| Design tokens: the type ramp, spacing and radius scales, motion profile | Themes and personalities (Frosted, Obsidian, Vista, …) |
| Accessibility bridges (AccessKit/ARIA) | Widget-level a11y semantics |
| Platform input (keyboard, mouse, touch) | Focus management, tab order |
| File dialogs, clipboard, system tray | File pickers with preview |
| Keyboard shortcut registry | Context menus, command palettes |

**Rule of thumb:** If it's about *how* pixels get to the screen, it's Lumina. If it's about *what* the user interacts with, it's lumina-ui.

### Module Structure

| Module | Purpose | Tests Without GPU? |
|--------|---------|-------------------|
| `api/` | Public types (`View`, `Style`, `Color`, `Signal`) | Yes |
| `app_loop/` | `winit` / headless event loop and frame pacing | Partial |
| `math/` | Pure algorithms (blur, closed-form springs) | Yes |
| `engine/` | Simulation loop, interpolation, damage tracking | Yes |
| `layout/` | Taffy Flexbox/Grid integration | Yes |
| `text/` | `parley`/`fontique`/`harfrust` typography, variable fonts, color emoji, optional SDF | Partial |
| `backend/` | `wgpu` pipelines, shaders, textures, and materials | No |
| `compositor/` | Multi-pass render orchestration and profiler | No |
| `platform/` | Desktop dialogs/clipboard/tray, Android, iOS, Linux DRM/KMS | Platform-specific |
| `tools/` | Inspector, hot reload, continuity recorder, timeline overlay | Partial |
| `a11y/` | AccessKit + ARIA bridge | Platform-specific |
| `web/` | WASM/Browser integration | wasm32 only |

### Why Lumina Is Fast

Most UI frameworks hit a wall around a few hundred elements. Lumina is built so the hot path is a memcpy, and it is honest about what sits in front of that memcpy.

#### Two ways in

```
Instance API   Rust [QuadInstance] ──► style split ──► GPU buffer ──► shader
                     (200 bytes)        (68 + 160 B)    (pointer cast)

Styled API     Rust [Quad + Style] ──► to_instance ──► same path as above
                (<= 416 B + <= 352 B,  (materials,
                 cold fields boxed)     ~270 ns each)
```

- **`QuadInstance`** is what the GPU reads, less a per-frame split into a 68-byte geometry row and a 160-byte appearance row that identical-looking quads share. Uploading it is a `bytemuck` cast of the whole slice. This is the path for anything that draws tens of thousands of shapes a frame: a plot, a particle overlay, a HUD over a game.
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

## Where Lumina Focuses

Lumina is a **GPU-only compositor** built in safe Rust. Different tools in the ecosystem make deliberate, reasonable trade-offs — here is where Lumina chooses to invest:

- **vs. platform compositors (Core Animation, DirectComposition, Wayland):** portable across macOS, Windows, Linux, and WebGPU with one shader pipeline, explicit GPU resource control, texture arrays, and compressed formats (`BC`/`ASTC`/`ETC2`) — at the cost of not blurring content outside your own window without OS compositor cooperation.
- **vs. game engines (Unity, Unreal, Godot, Bevy):** smaller focused footprint (`~6 MB` stripped desktop binary with `opt-level = "z"` and bundled Inter, measured Dec 2026 on macOS aarch64), fast incremental Rust builds, and UI-first layout, text, IME, and accessibility rather than a 3D scene engine.
- **vs. C/C++ graphics libraries (Skia, Cairo, NanoVG) and pure-Rust 2D renderers (Vello):** Skia/Cairo/NanoVG carry C/C++ build toolchains; Vello is pure Rust and excels at general 2D path rendering (including CPU fallback). Lumina is GPU-only by design and focuses on SDF primitives, multi-pass backdrop blur, optical materials, and retained-tree compositing rather than general vector-path rasterization.
- **vs. Rust UI toolkits (egui, iced, Slint, Floem, GPUI):** As of late 2026, none of iced, egui, Slint, or Floem ships built-in multi-pass backdrop blur or optical glass materials. Lumina treats those compositor effects as shared infrastructure underneath `lumina-ui` or any framework that wants them.

### Notable Engine Capabilities

| Capability | What It Enables |
|---|---|
| **TextureArray** | Render 256+ different textures with one bind group switch for icons, tiles, or thumbnails |
| **StreamingTexture** | Double-buffered 4K texture uploads without frame stalls for video or camera feeds |
| **TextureStagingBuffer** | Non-blocking background texture uploads synchronized on the GPU timeline |
| **Portable blur & glass pipeline** | Multi-pass Gaussian/Kawase backdrop blur, vibrancy, and refractive displacement across Vulkan, Metal, DX12, and WebGPU |
| **Wide-gamut Display P3 SDR & HDR (`hdr` feature)** | Opt-in Display P3 SDR swapchains (`ColorGamut::DisplayP3`, zero extra features) plus 16-bit float textures and configurable tone mapping for HDR displays |
| **SDF shapes + textures** | Analytical rounded rects, squircles, stars, and polygons with texture blending in one draw call |
| **GPU pass profiling (`profiler` feature)** | App-facing per-pass GPU timestamps (`wgpu::QuerySet`) plus CPU phase, damage, and cache telemetry |
| **Agent-drivable devtools (`lumina-devtools`)** | WebSocket + MCP server for launching, inspecting, driving, profiling, and screenshotting apps |

### Future Exploration

| Area | Use Case |
|---|---|
| **GPU mipmap generation** | Regenerate mipmaps on-GPU for dynamic textures every frame |
| **Runtime atlas packing** | Auto-consolidate small textures to reduce bind switches at runtime |
| **Priority texture streaming** | Prioritize visible textures and defer offscreen loads |
| **Sparse virtual textures** | Very large tiled images (maps, zoomable canvases) loading only visible tiles |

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
| Phase 13 | Embedded Optimization | Planned |

### What's Complete

- **SDF renderer** with stylized effects (skew, rotation, distortion, textures)
- **Shape primitives** — ellipse, triangle, polygon, polyline, star, line, callout, and analytical GPU vector path (`Shape::Path`) shapes with SDF rendering
- **Multi-pass compositor** with real-time blur and backdrop effects
- **Text rendering** with `parley` + `fontique` + `harfrust` (shaping, variable fonts, optical sizing, ligatures, emoji)
- **Flexbox/Grid layout** via Taffy
- **Reactive state** — Signal/Effect/Computed with automatic dependency tracking
- **Spring physics** for natural, interruptible animations
- **Headless testing**: rendered output checked by pixel assertions and same-run reftests, with a side-by-side review of every scene a change moves
- **Accessibility** via AccessKit (desktop) and ARIA (web)
- **WASM/Web** with TypeScript definitions and framework guides (React/Vue/Svelte)
- **DRM/KMS** direct rendering for embedded and kiosk (Linux)
- **Desktop integration** — non-blocking and blocking file dialogs, system tray, menus, clipboard, keyboard shortcuts
- **IME support** — ImeEvent, winit/web bridges, preedit styling for CJK and international input
- **GPU profiling** — per-pass GPU timestamps (`wgpu::QuerySet`), frame profiler with rolling p95 stats and in-engine overlay
- **Visual debugging** — F12 element inspector, z-index/layer/material/wireframe debug overlays, theme hot reload, animation timeline scrubber
- **Devtools protocol** — WebSocket server streaming widget trees, frame captures, and tracing spans; MCP server (`lumina-devtools`) lets AI agents launch, inspect, drive, and screenshot apps

### What's Next

- **On-device DRM/KMS & modest-hardware verification** — profiling on laptop iGPU / handheld hardware and verifying Linux DRM/KMS on physical displays
- **Physical iOS hardware & mobile screen readers** — verifying iOS on physical devices and wiring TalkBack (`NativeActivity`) / VoiceOver (`accesskit_ios`) mobile accessibility
- **Hot reload beyond themes** — today theme files reload live; broader view/asset hot reload is future work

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

# Build (requires Rust 1.96+)
cargo build

# Run tests
cargo test --lib                      # Quick: unit tests only
cargo test --features testing --lib   # Full: includes test harness
cargo test --features testing         # All: includes integration tests

# Visual tests (GPU required)
cargo test --features testing,hdr,text-sdf,svg -- --ignored   # Run visual tests
scripts/review_renders.sh                             # Scenes your branch moved, side by side

# Run examples
cargo run --example starter          # The screen to copy: views, tokens, no measured value
cargo run --release --example desktop_shell # Interactive desktop shell: glass, foreign GPU texture, springs, scroll cache
cargo run --example hello_lumina     # The quad path: shapes drawn without a view tree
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
- **AI contributions** — welcome, with clear standards for documentation, code clarity, and visual tests. The tool doesn't matter; the output quality does.
- **Platform vendor contributions** — the feature gate architecture lets organizations like Apple, Google, KDE, or System76 contribute platform-specific features (frame pacing, color extraction, display server backends) independently and maintain them on their own timeline, without affecting other users or requiring universal consensus.

### Quick Reference

- `unsafe_code = "forbid"` across `lumina-engine` (every target); unavoidable OS FFI isolated in small, zero-`unsafe fn` platform bridge crates (`crates/lumina-macos-shell`, `crates/lumina-ios-platform`, `crates/lumina-android-platform`)
- `missing_docs = "warn"` for all public items
- `unwrap_used` / `expect_used` / `panic` denied in library code via `Cargo.toml` + `clippy.toml` (`cargo lint`)
- Pure logic in `math/` for GPU-free testing
- All changes must maintain test coverage
- Visual changes require visual tests

## Security

Lumina's architecture shrinks the UI attack surface by design:

- **`unsafe_code = "forbid"`** enforced across `lumina-engine` on every target; unavoidable OS FFI is quarantined in small, zero-`unsafe fn` platform bridge crates (inventoried in [docs/analyses/UNSAFE_BOUNDARY.md](https://github.com/lumina-rs/lumina/blob/main/docs/analyses/UNSAFE_BOUNDARY.md))
- **No panics in production code** — `Result` and `Option` everywhere, enforced by Clippy `unwrap_used` / `expect_used` / `panic = "deny"`
- **Dependencies scanned** with `cargo-deny` (advisories, licenses, bans) and `cargo-audit` (RustSec CVE database)
- **Bounded GPU buffers** with compile-time size limits — no unbounded allocations in the render hot path
- **No C dependencies in core** — no bindgen or bundled C libraries; only a small, audited OS FFI boundary in the platform bridge crates
- **No browser engine** — XSS, CSRF, clickjacking, prototype pollution, and DOM-based attacks are structurally absent from the UI runtime

For the full security posture and ongoing hardening work, see [docs/analyses/SECURITY_AUDIT.md](https://github.com/lumina-rs/lumina/blob/main/docs/analyses/SECURITY_AUDIT.md).

Found a security issue? Please report it privately via GitHub Security Advisories on the repository.

## Dependencies

| Crate | Why |
|-------|-----|
| `wgpu` | Portable GPU abstraction (Vulkan/Metal/DX12/WebGPU) |
| `winit` | Cross-platform windowing |
| `taffy` | Pure Rust Flexbox/Grid |
| `glam` | SIMD math |
| `bytemuck` | Zero-cost buffer casting |
| `parley` + `fontique` + `wuff` | Pure-Rust text shaping, variable fonts, font discovery, and WOFF/WOFF2 decoding (optional, `text` feature) |
| `accesskit` | Native accessibility (optional, `a11y` feature) |
| `image` | Raster image decoding — PNG/JPEG/WebP (`raster-images`), extra formats (`raster-images-extra`), PNG-only (`png`) |
| `resvg` | Pure-Rust SVG rasterization (optional, `svg` feature) |
| `fontdf` | Pure-Rust SDF font atlas generation (optional, `text-sdf` feature) |
| `skrifa` + `tiny-skia` | COLRv1 color emoji & color-font rendering (optional, `color-fonts` feature) |
| `miniz_oxide` | Pure-Rust `FlateDecode` compression for vector PDF 1.7 export (optional, `pdf` feature) |
| `arboard` | Clipboard (optional, `clipboard` / `desktop` feature) |
| `rfd` | Native file dialogs (optional, `file-dialogs` / `desktop` feature) |
| `tray-icon` | System tray (optional, `desktop` feature; links GTK3 on Linux) |

No C dependencies in the core compositor. Opt out of `desktop` (`default-features = false`) when you don't need system tray or native file dialogs.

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

### Third-party notices

See [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) for bundled third-party assets. With the default `default-fonts` feature enabled, compiled binaries embed the **Inter** font family under the SIL Open Font License 1.1 ([fonts/Inter-LICENSE.txt](fonts/Inter-LICENSE.txt)), so distributed binaries should include its notice (or disable `default-fonts`).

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
