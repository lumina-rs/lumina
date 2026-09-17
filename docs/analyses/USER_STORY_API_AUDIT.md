# User Story API Audit

**Date:** 2025-12-18
**Last Updated:** 2026-09-06
**Purpose:** Systematic validation of Lumina's API against user story requirements to prevent implementation oversights.

> **2026-03-12 Update:** Both critical gaps identified in this audit have been resolved:
> - **Shape primitives** — COMPLETE. Triangle, ellipse, arc, polygon, star, diamond, chevron, arrow, callout, polyline all implemented with golden tests.
> - **Cursor styles** — COMPLETE. `CursorStyle` enum with 37 variants in `src/api/cursor.rs`, `Style::cursor()` builder.
> - **Line primitive** — COMPLETE. `Shape::line()` with `CapStyle` and configurable thickness.
>
> Remaining planned gap: **IME support** (Phase 8.5) — now also COMPLETE (`ImeEvent`, `ImeState`, `PreeditStyle`).
>
> **Next audit due:** Before 1.0 release candidate.

---

## Audit Methodology

For each user story, extract **concrete UI requirements** (not abstract goals) and map them to current API capabilities. A requirement is either:
- **Implemented** - API exists and is functional
- **Planned** - In implementation plan, not yet done
- **Missing** - Not in plan, needs to be added
- **Out of Scope** - Belongs in lumina-ui or external crate

---

## User Story 1: Sarah (Web WASM Developer)

**Persona:** Senior Frontend Engineer building a crypto trading dashboard
**Context:** React app with Lumina rendering to canvas, 5,000+ updating data points at 60fps

### Concrete Requirements

| Requirement | Derived From | Status | API/Notes |
|-------------|--------------|--------|-----------|
| WebGL2/WebGPU rendering | "WebGL2 (via wgpu)" | **Implemented** | `WebContext` |
| Canvas rendering target | "takes over the Canvas" | **Implemented** | `wasm-bindgen` integration |
| JS↔Rust bridge | "wasm-bindgen to send WebSocket data" | **Implemented** | `LuminaApp`, signal wrappers |
| Flexbox layout | "mimics CSS Flexbox" | **Implemented** | Taffy integration |
| Browser accessibility sync | "syncs UI graph to Accessibility Tree" | **Implemented** | `WebAccessibilityBridge` |
| "Glass" panels | visual style | **Implemented** | `backdrop_blur`, gradients |
| High data density (5000+ elements) | performance requirement | **Implemented** | Instance batching |
| Number/text updates at 60fps | performance requirement | **Implemented** | Text rendering |
| **Charts (line, candlestick)** | "trading dashboard" | **Out of Scope** | lumina-ui or dedicated crate |
| **Data tables** | trading UI pattern | **Out of Scope** | lumina-ui |
| TypeScript types | developer ergonomics | **Implemented** | `lumina.d.ts` |
| IME support | international users | **Planned** | Phase 8.5 |

### Gaps Identified

1. **Chart primitives** - Sarah needs line charts, candlestick charts. This is lumina-ui scope, BUT Lumina needs the underlying primitives:
   - **Line drawing** - Currently no dedicated line primitive. Workaround: very thin rectangles
   - **Filled areas** (for area charts) - Can use polygons (once Shape primitives land)

**Recommendation:** Shape primitives (already planned) covers most needs. Line primitive could be a specialized shape or thin rectangle.

---

## User Story 2: Marcus (Indie Desktop Tool)

**Persona:** Indie developer building a node-based audio synthesizer
**Context:** Standalone desktop app, "Persona 5" aesthetic, 144Hz monitor

### Concrete Requirements

| Requirement | Derived From | Status | API/Notes |
|-------------|--------------|--------|-----------|
| Brushed metal textures | "Uber-Material shader" | **Implemented** | `TextureId`, `texture_mix` |
| Skewed containers | "Persona 5 aggressive look" | **Implemented** | `skew_x`, `rotation` |
| Spring physics animations | "knobs and sliders feel heavy" | **Implemented** | `math::spring` |
| 144Hz rendering | "Mailbox presentation mode" | **Implemented** | `PresentationMode::Mailbox` |
| Keyboard shortcuts | "Cmd+S to save, Cmd+Z to undo" | **Implemented** | `ShortcutRegistry`, `Shortcut` |
| Native file dialogs | "importing/exporting patches" | **Implemented** | `FileDialog` (rfd) |
| System tray icon | "quick access when minimized" | **Implemented** | `SystemTray` (tray-icon) |
| Drag & drop | "import audio samples" | **Implemented** | `DragDropHandler` |
| SDF shadows | visual style | **Implemented** | `shadow_softness`, `shadow_color` |
| **Knob controls** | audio synth UI | **Out of Scope** | lumina-ui |
| **Sliders** | audio synth UI | **Out of Scope** | lumina-ui |
| **Node graph connections** | node-based editor | **Out of Scope** | lumina-ui or app-specific |
| **Circular progress/meters** | audio level meters | **Missing** | Need ellipse shape (planned) |
| **Triangular play buttons** | transport controls | **Missing** | Shape primitives (planned) |
| **Hexagonal module layouts** | "modular synth aesthetic" | **Missing** | Shape primitives (planned) |
| IME support | international users | **Planned** | Phase 8.5 |
| **Cursor styles** | pointer, resize handles | **Missing** | Not in plan |
| Hot-reload styles | rapid iteration | **Implemented** | `HotReloader` |
| Visual inspector | debugging layouts | **Implemented** | `Inspector` |
| Physics recorder | tuning animations | **Implemented** | `PhysicsRecorder` |

### Gaps Identified

1. **Shape primitives** (already planned) - Blocks: play/pause buttons, hexagonal layouts, circular meters
2. **Cursor style management** - Marcus needs different cursors for:
   - Default arrow
   - Pointer (hover over clickable)
   - Resize handles (N-S, E-W, NE-SW, NW-SE) for resizing panels
   - Text cursor for input fields
   - Grabbing hand for dragging nodes
   - **Status:** Not in implementation plan. Needs to be added.

3. **Line/connection drawing** - Node graphs need bezier curves or lines connecting nodes
   - **Status:** Not in scope for Lumina (app-specific rendering)
   - **Recommendation:** Provide line primitive or polyline for basic needs

---

## User Story 3: Elias (OS Compositor)

**Persona:** Systems programmer building a Rust-based OS shell
**Context:** DRM/KMS direct rendering, no window manager, 720p to 4K scaling

### Concrete Requirements

| Requirement | Derived From | Status | API/Notes |
|-------------|--------------|--------|-----------|
| DRM/KMS direct framebuffer | "runs on raw display buffer" | **Implemented** | `DrmDevice`, Phase 9 |
| Blur/glass effects | "Glass Shell" | **Implemented** | `backdrop_blur` |
| SDF scaling (720p to 4K) | "scales perfectly" | **Implemented** | SDF architecture |
| Window buffer composition | "Layer in render graph" | **Implemented** | `OverlayCompositor` |
| Window decorations (shadows) | "drop shadows and borders" | **Implemented** | `shadow_*`, `border_*` |
| **Taskbar** | OS shell | **Out of Scope** | App-level composition |
| **Start Menu / dropdown menus** | OS shell | **Partial** | Layout works, missing callout shapes |
| **Dropdown indicators** | menu triangles | **Missing** | Shape primitives (planned) |
| **Tooltip pointers** | callout triangles | **Missing** | Shape primitives (planned) |
| **System tray** | taskbar icons | **Implemented** | `SystemTray` |
| **Clock/text rendering** | taskbar | **Implemented** | Text rendering |
| **Window minimize/maximize/close buttons** | decorations | **Partial** | Rectangles work, × icon needs shape or texture |
| evdev input | keyboard/mouse | **Implemented** | `InputProcessor` |
| Touch gestures | touchscreen devices | **Implemented** | `TouchGesture` |

### Gaps Identified

1. **Shape primitives** (already planned) - Blocks: dropdown arrows, tooltip pointers, close/minimize icons (if vector)
2. **Window management primitives** - Elias needs:
   - Resize handles with appropriate cursors → **Cursor styles missing**
   - Window snap zones → App-level, not Lumina scope

3. **Icon rendering** - OS shells need many small icons:
   - Could use textures (current approach)
   - Could use shape primitives (triangles, circles, X shapes)
   - Could use icon font → Already supported via text rendering
   - **Status:** Adequate via existing methods

---

## User Story 4: Alex (Game UI Integrator)

**Persona:** Gameplay programmer building Sci-fi RPG HUD with Bevy
**Context:** Overlay rendering on top of 3D scene, shared wgpu context

### Concrete Requirements

| Requirement | Derived From | Status | API/Notes |
|-------------|--------------|--------|-----------|
| Render to texture | "renders into wgpu::TextureView" | **Implemented** | `OverlayCompositor` |
| Shared wgpu context | "shares Device with game engine" | **Implemented** | Constructor takes &Device |
| Transparent overlay | "composites on top of 3D" | **Implemented** | Alpha blending |
| World-space UI projection | "floating health bars" | **Partial** | `world_to_screen` helper exists |
| SDF sharpness at zoom | "remains sharp when camera zooms" | **Implemented** | SDF architecture |
| Holographic/Elden Ring textures | "texture masking support" | **Implemented** | `TextureId`, `texture_mix` |
| **Health bars** | HUD element | **Implemented** | Rectangles with gradients |
| **Triangular indicators** | directional UI | **Missing** | Shape primitives (planned) |
| **Hexagonal cooldowns** | ability UI | **Missing** | Shape primitives (planned) |
| **Diamond markers** | quest/waypoint icons | **Missing** | Shape primitives (planned) |
| **Circular progress (ability cooldowns)** | HUD element | **Missing** | Need ellipse + masking |
| **Inventory grid** | item management | **Implemented** | Grid layout (Taffy) |
| Bevy integration crate | ecosystem | **Planned** | Phase 12: `lumina-bevy` |

### Gaps Identified

1. **Shape primitives** (already planned) - Blocks: directional indicators, cooldown shapes, markers
2. **Circular progress/pie charts** - Ability cooldowns often shown as circular "filling" animation
   - Requires: Ellipse shape (planned) + angular masking or shader
   - **Status:** Partially addressed by Shape primitives, may need additional work
3. **Radial menus** - Common game UI pattern (weapon wheels, ability selection)
   - Built from: Ellipse + angular segments
   - **Status:** Possible once ellipse shape lands

---

## User Story 5: Ravi (Embedded Kiosk)

**Persona:** Lead Engineer building smart oven/industrial control interface
**Context:** ARM64, limited RAM, touch screen, 480p to 1080p

### Concrete Requirements

| Requirement | Derived From | Status | API/Notes |
|-------------|--------------|--------|-----------|
| DRM/KMS framebuffer | "writing directly to framebuffer" | **Builds; unverified on a device** | `DrmPresenter` (GPU render, readback, dumb-buffer page flip); see `EMBEDDED_DRM_ROUTE_STATUS.md` |
| Touch screen input | "capacitive touch screen" | **Builds; unverified on a device** | `InputProcessor` → `ViewTree::handle_evdev_event`; see `EMBEDDED_DRM_ROUTE_STATUS.md` |
| Swipe gesture physics | "scroll velocity" | **Partial** | evdev touches run the same `handle_touch` slop/scroll-steal/momentum path as winit; the kiosk loop does not tick scroll physics yet |
| Resolution independence | "480p to 1080p" | **Implemented** | SDF, `DisplayConfig` |
| 60fps scrolling | performance | **Partial** | Damage tracking, batching; renderer is not wired to a DRM display |
| Minimal binary size | "constrained hardware" | **Implemented** | Feature flags |
| **Recipe list (scrollable)** | app UI | **Implemented** | Overflow::Hidden + scroll |
| **Play/stop buttons** | media controls | **Missing** | Triangle shape (planned) |
| **Temperature display** | sensor readout | **Implemented** | Text rendering |
| **Directional indicators** | navigation arrows | **Missing** | Triangle shape (planned) |
| **Warning symbols** | alerts (triangular caution) | **Missing** | Triangle shape (planned) |
| **Progress bars** | cooking progress | **Implemented** | Rectangles |
| **Circular knobs** | temperature control | **Missing** | Ellipse shape (planned) |
| Touch-friendly hit targets | accessibility | **Implemented** | Layout sizing |

### Gaps Identified

1. **Shape primitives** (already planned) - Blocks: play/stop, navigation arrows, warning symbols, circular controls
2. **DRM/KMS route is unverified on a device** - it builds, presents renderer output by copy, and takes evdev input, but has only run against tests. Open items: `EMBEDDED_DRM_ROUTE_STATUS.md`.

---

## Universal Ergonomics Audit

| Feature | Status | Notes |
|---------|--------|-------|
| Fluent Builder API | **Implemented** | `Style::new().background().corner_radius()...` |
| Hot-Reload Styles | **Implemented** | `HotReloader`, TOML-based |
| Visual Inspector | **Implemented** | `Inspector`, F12 toggle |
| Physics Recorder | **Implemented** | `PhysicsRecorder`, timeline scrubber |
| Figma Bridge | **Deferred** | Separate crate, not in scope |

---

## Summary: Critical Gaps

### Already Identified & Planned

| Gap | Blocking Stories | Planned Phase | Document |
|-----|------------------|---------------|----------|
| Shape primitives (triangles, ellipses, polygons) | 2, 3, 4, 5 | New | `SHAPE_PRIMITIVES_DESIGN.md` |
| IME support | 1, 2, 5 | Phase 8.5 | `MASTER_IMPLEMENTATION_PLAN.md` |

### Newly Identified - Need to Add

| Gap | Blocking Stories | Recommended Action |
|-----|------------------|-------------------|
| **Cursor style management** | 2, 3 | Add `CursorStyle` enum to Phase 14B or new phase |
| **Line primitive** | 1 (charts), 2 (node connections) | Consider as Shape variant or thin rect |

### Out of Scope (lumina-ui)

These are mentioned in user stories but belong in lumina-ui, not Lumina core:
- Charts (line, candlestick, bar)
- Data tables
- Knobs, sliders, buttons
- Text input fields
- Node graph editors
- Tooltips (the UI component, not the pointer shape)

---

## Cursor Style Gap Analysis

**Problem:** Users expect cursor to change based on context (pointer over clickable, resize handles, text fields). Currently no API for this.

**Required Cursors:**
- `Default` - Standard arrow
- `Pointer` - Hand/finger for clickable elements
- `Text` - I-beam for text input
- `Crosshair` - Precision selection
- `Move` - Four-way arrows for dragging
- `ResizeNS` - North-south resize
- `ResizeEW` - East-west resize
- `ResizeNESW` - Diagonal resize
- `ResizeNWSE` - Diagonal resize
- `NotAllowed` - Blocked action
- `Wait` - Loading/busy
- `Grab` / `Grabbing` - Drag handles

**Implementation Options:**
1. **Via winit** - `winit::window::Window::set_cursor_icon()` - simplest, platform-native
2. **Custom rendering** - Render cursor as Lumina shape - more complex, custom look

**Recommendation:** Use winit for standard cursors (Phase 14B.3 already mentions this). Add:
```rust
pub enum CursorStyle {
    Default, Pointer, Text, Crosshair, Move,
    ResizeNS, ResizeEW, ResizeNESW, ResizeNWSE,
    NotAllowed, Wait, Grab, Grabbing,
}

impl Style {
    pub fn cursor(self, cursor: CursorStyle) -> Self { ... }
}
```

---

## Action Items

1. **Shape Primitives** - Proceed with implementation per `SHAPE_PRIMITIVES_DESIGN.md`
2. **Cursor Styles** - Add to Phase 14B or create focused PR
3. **Line Primitive** - Evaluate whether to add `Shape::Line` or document thin-rectangle pattern
4. **IME** - Continue with Phase 8.5 as planned

---

## Audit Schedule

This audit should be repeated:
- After each major phase completion
- Before any 1.0 release candidate
- When user stories are updated

**Next Audit Due:** After Shape Primitives implementation
