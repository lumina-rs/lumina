# Foreign Texture Compositing Plan

> **Status:** PHASE 1 COMPLETE
>
> **Goal:** Let applications embed non-Lumina-rendered content (web engines, PDF viewers, terminals, game viewports) into a Lumina UI by compositing externally-rendered GPU textures.

---

## Motivation

A toolkit that wants to be a real application shell — especially for an OS like Redox — must support applications that render their own content. A web browser uses Lumina-ui for tabs, toolbar, and status bar, but the page content is rendered by a web engine (Servo, WebRender). A PDF viewer, terminal emulator, or game has the same split: Lumina chrome around a foreign content area.

Today, Lumina owns the entire render pipeline from quad submission to swapchain present. There is no way to say "this rectangle is rendered by someone else."

### Use Cases

| Application | Lumina chrome | Foreign content |
|-------------|--------------|-----------------|
| Web browser | Tab bar, URL bar, bookmarks, status bar | Page content (WebRender/Skia) |
| PDF viewer | Toolbar, sidebar, page controls | Rendered pages (pdf.js, Poppler) |
| Terminal | Tab bar, settings panel | Terminal grid (custom renderer) |
| Game launcher | Library UI, friends list, store | Game viewport (wgpu/Vulkan) |
| IDE | File tree, toolbar, panels | Code editor (custom text renderer) |

---

## Architecture

### Core Concept

The foreign renderer and Lumina share the same `wgpu::Device`. The foreign renderer writes to a GPU texture. Lumina composites that texture into the correct viewport area using the existing blit pipeline. No CPU readback. No pixel copies.

```
┌──────────────────────────────────────────────────────────────────┐
│  Application Process                                             │
│                                                                  │
│  ┌───────────────────┐         ┌──────────────────────────────┐  │
│  │  lumina-ui Shell   │         │  Foreign Renderer            │  │
│  │                    │         │                              │  │
│  │  toolbar()         │         │  Uses SAME wgpu::Device      │  │
│  │  tab_bar()         │         │  Renders to shared texture   │  │
│  │  viewport(tex) ◄───┼─ ref ──┤  via own render passes       │  │
│  │  status_bar()      │         │                              │  │
│  └────────┬───────────┘         └──────────────┬───────────────┘  │
│           │                                     │                 │
│           ▼                                     ▼                 │
│  ┌──────────────────────────────────────────────────────────────┐  │
│  │  Shared wgpu::Device + Queue                                │  │
│  │                                                              │  │
│  │  Per frame:                                                  │  │
│  │   1. Foreign renderer encodes passes → shared texture        │  │
│  │   2. Lumina encodes shell + blits shared texture → surface   │  │
│  │   3. Single queue.submit([foreign_cmds, lumina_cmds])        │  │
│  └──────────────────────────────────────────────────────────────┘  │
│           │                                                       │
│           ▼                                                       │
│       wgpu Surface → Screen                                       │
└──────────────────────────────────────────────────────────────────┘
```

### Why Shared Device, Not Subsurfaces

Subsurfaces (Wayland `wl_subsurface`, macOS `CALayer`, Orbital surfaces) are a platform-specific optimization. Shared-device compositing is the **universal** approach — it works everywhere wgpu runs with zero platform integration.

`lumina-orbital` can later promote a viewport to a native Orbital subsurface for multi-process isolation, but that's an enhancement layered over the same API. App code doesn't change:

```rust
// Same API regardless of backend strategy
viewport(content_texture)
    .on_input(|event| engine.handle_input(event))
    .flex(1.0)
```

---

## Current State

### What Already Exists

| Piece | Status | Location |
|-------|--------|----------|
| `Renderer::device_arc()` / `queue_arc()` | **Exists** | `backend/renderer.rs:650,665` |
| `TextureManager` with `load_rgba()`, `update()` | **Exists** | `backend/textures.rs` |
| `BlitPipeline` with positioned compositing | **Exists** | `backend/pipelines/blit.rs` |
| `TextureId` handle system | **Exists** | `api/style/enums.rs` |
| Render-to-texture for ViewTrees | **Exists** | `compositor/`, `backend/renderer.rs:2596` |

### What's Missing

| Piece | Scope | Phase |
|-------|-------|-------|
| `ForeignTexture` — register external `wgpu::TextureView` | New type + registration path | 1 |
| Frame synchronization callback | `pre_render` hook | 1 |
| `viewport()` widget in lumina-ui | New widget | 2 |
| Input forwarding from viewport to foreign renderer | Event plumbing | 2 |
| Resize coordination | Texture recreation on layout change | 2 |

---

## Phase 1: ForeignTexture Primitive (Lumina)

### 1.1 ForeignTexture Type

A handle representing an externally-created GPU texture that Lumina can composite.

```rust
// src/api/foreign_texture.rs

/// A GPU texture created and rendered to by external code.
/// Lumina composites this into the scene without owning or managing the texture.
#[derive(Debug, Clone)]
pub struct ForeignTexture {
    id: ForeignTextureId,
    view: Arc<wgpu::TextureView>,
    size: (u32, u32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ForeignTextureId(u32);
```

Key difference from `TextureId`: Lumina does **not** own the underlying `wgpu::Texture`. The application creates it, renders to it, and is responsible for its lifetime. Lumina only holds an `Arc<wgpu::TextureView>` for reading during compositing.

### 1.2 Registration API

```rust
// On Renderer
impl Renderer<'_> {
    /// Register an externally-created texture for compositing.
    ///
    /// The texture must be created on the same wgpu::Device as this renderer
    /// and its format must match the renderer's current render target format.
    /// The application is responsible for rendering content to it before each frame.
    pub fn register_foreign_texture(
        &mut self,
        view: Arc<wgpu::TextureView>,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> Result<ForeignTextureId, FormatMismatchError> { ... }

    /// Update the texture view (e.g., after resize or format change).
    pub fn update_foreign_texture(
        &mut self,
        id: ForeignTextureId,
        view: Arc<wgpu::TextureView>,
        size: (u32, u32),
        format: wgpu::TextureFormat,
    ) -> Result<(), FormatMismatchError> { ... }

    /// Remove a foreign texture registration.
    pub fn unregister_foreign_texture(&mut self, id: ForeignTextureId) { ... }
}
```

### 1.3 Compositing Integration

The blit pipeline already supports positioned texture compositing (`BlitPositionedParams`). Foreign textures plug into this path:

1. During `Frame::present()`, after main quad rendering, iterate registered foreign textures that have associated viewport bounds
2. For each, encode a positioned blit from the foreign texture to the output at the viewport's screen-space rect
3. This happens after shell rendering so foreign content appears "inside" the viewport area

```
Frame render order:
  1. Occlusion cull
  2. RTT (render-to-texture) for transformed ViewTrees
  3. Main shell rendering (quads + text)
  4. Foreign texture compositing  ← NEW
  5. HDR tone-mapping (if enabled)
  6. Present
```

### 1.4 Frame Synchronization

The application needs to know when to render foreign content so it's ready before Lumina reads it.

```rust
impl Renderer<'_> {
    /// Register a callback invoked before each frame render.
    /// Foreign renderers should encode their GPU commands here.
    pub fn on_pre_render<F>(&mut self, callback: F)
    where
        F: FnMut(&wgpu::Device, &wgpu::Queue, &mut wgpu::CommandEncoder) + 'static
    { ... }
}
```

The callback receives the shared encoder so foreign commands and Lumina commands are submitted together in a single `queue.submit()`, guaranteeing execution order.

**Alternative:** If the foreign renderer needs its own encoder (e.g., for complex multi-pass rendering), it can submit a separate `CommandBuffer` which Lumina includes in the same `queue.submit()` batch:

```rust
pub fn on_pre_render<F>(&mut self, callback: F)
where
    F: FnMut(&wgpu::Device, &wgpu::Queue) -> Option<wgpu::CommandBuffer> + 'static
{ ... }
```

### 1.5 Bind Group Management

Foreign textures need bind groups compatible with the blit pipeline. Two options:

**Option A:** Create a bind group at registration time, update on `update_foreign_texture()`.

**Option B:** Create bind groups lazily per-frame (simpler, slight overhead).

Recommend **Option A** — registration is infrequent, and it mirrors how `TextureManager` already caches bind groups.

---

## Phase 2: Viewport Widget (lumina-ui)

### 2.1 The `viewport()` Widget

```rust
// lumina-ui: src/widgets/viewport.rs

/// Displays foreign-rendered content and forwards input events.
pub fn viewport(
    texture: ForeignTextureId,
    on_input: impl Fn(ViewportEvent) + 'static,
) -> View {
    View::new()
        .style(Style::new().fill())
        .foreign_texture(texture)
        .role(Role::Canvas)
        .label("Content viewport")
        .on_pointer_event(move |event| {
            on_input(ViewportEvent::Pointer(event));
            EventResult::Consume
        })
        .on_key_event(move |event| {
            on_input(ViewportEvent::Key(event));
            EventResult::Consume
        })
}
```

### 2.2 Input Forwarding

The viewport consumes all pointer and keyboard events within its bounds and forwards them to the foreign renderer via callback. Events are translated to viewport-local coordinates.

```rust
pub enum ViewportEvent {
    Pointer(PointerEvent),
    Key(KeyEvent),
    Scroll(ScrollEvent),
    Ime(ImeEvent),
    /// Layout size or render target format changed.
    /// Foreign renderer must recreate its texture to match.
    Reconfigure { width: u32, height: u32, format: wgpu::TextureFormat },
}
```

The `Reconfigure` variant is critical — when the viewport's layout size changes or Lumina switches render modes (SDR ↔ HDR), the foreign renderer must recreate its texture at the new size/format and call `update_foreign_texture()`.

### 2.3 View Integration

The View struct needs a new field to associate a foreign texture:

```rust
// In View
pub fn foreign_texture(mut self, id: ForeignTextureId) -> Self {
    self.foreign_texture_id = Some(id);
    self
}
```

During layout, the renderer records the screen-space bounds of any view with a `foreign_texture_id`. During compositing (Phase 1.3), it uses those bounds to position the blit.

### 2.4 Z-Order and Clipping

Foreign textures must respect Lumina's z-ordering and clipping:

- If a Lumina view overlaps the viewport (e.g., a dropdown menu), the dropdown renders on top
- If the viewport is inside a scrollable container, the foreign texture is clipped to the scroll bounds
- This falls out naturally from render order: foreign textures blit at a specific z-layer, and subsequent Lumina content renders on top

---

## Phase 3: Platform Enhancement (lumina-orbital)

> Future work. Not required for the core feature.

`lumina-orbital` can detect viewports and promote them to Orbital subsurfaces for multi-process isolation. The foreign renderer runs in a sandboxed process with its own GPU context. Orbital's compositor handles the layering.

This is an optimization — the app developer's code is identical. The `viewport()` widget API doesn't change.

---

## Example: Browser on Lumina

```rust
use lumina::prelude::*;
use lumina_ui::prelude::*;

fn main() {
    let app = lumina::App::new();

    // Foreign renderer shares Lumina's GPU context
    let device = app.renderer().device_arc();
    let queue = app.renderer().queue_arc();
    let engine = servo::Engine::new(device.clone(), queue.clone());

    // Engine renders to this texture
    let web_texture = engine.create_output_texture(1280, 720);
    let viewport_id = app.renderer_mut()
        .register_foreign_texture(web_texture.view(), (1280, 720));

    // Sync: engine renders before Lumina composites
    app.renderer_mut().on_pre_render(move |device, queue| {
        engine.render_frame(device, queue)
    });

    // State
    let url = Signal::new("https://example.com".into());
    let tabs = Signal::new(vec![Tab::new("Example")]);
    let active_tab = Signal::new(0usize);

    app.run(move || {
        vstack(vec![
            tab_bar(&tabs, &active_tab),
            navigation_bar(&url),
            viewport(viewport_id, move |event| {
                engine.handle_input(event);
            }).flex(1.0),
            status_bar(&engine.status()),
        ])
    });
}
```

---

## Implementation Order

| Phase | Work | Where | Depends On |
|-------|------|-------|------------|
| 1.1 | `ForeignTexture` type + `ForeignTextureId` | lumina | — |
| 1.2 | Registration API on `Renderer` | lumina | 1.1 |
| 1.5 | Bind group creation for foreign textures | lumina | 1.2 |
| 1.3 | Compositing in `Frame::present()` | lumina | 1.5 |
| 1.4 | `on_pre_render` frame sync hook | lumina | — |
| 2.1 | `viewport()` widget | lumina-ui | 1.2 |
| 2.2 | Input forwarding + `ViewportEvent` | lumina-ui | 2.1 |
| 2.3 | `View::foreign_texture()` + layout bounds tracking | lumina | 1.3, 2.1 |
| 2.4 | Z-order and clipping validation | lumina | 2.3 |
| 3 | Orbital subsurface promotion | lumina-orbital | 2.1 |

---

## Design Decisions

| Decision | Choice | Rationale |
|----------|--------|-----------|
| Compositing strategy | Shared wgpu::Device | Universal — works everywhere wgpu runs, no platform integration needed |
| Texture ownership | App owns, Lumina borrows `Arc<TextureView>` | Lumina shouldn't manage foreign renderer lifecycles |
| Frame sync | `on_pre_render` callback | Single `queue.submit()` guarantees ordering without fences |
| Bind groups | Eager at registration | Mirrors TextureManager pattern, avoids per-frame allocation |
| Input model | Forward all events, let foreign renderer handle | Lumina can't interpret foreign content semantics |
| Subsurface promotion | Deferred to lumina-orbital | Keep core portable; platform optimization is opt-in |
| Color space / format | Validate at registration, reject mismatches | Foreign renderer is responsible for matching Lumina's format — no silent conversion |

## Resolved Questions

1. **Color space / HDR** — Registration validates that the foreign texture format matches Lumina's render target format (`Bgra8UnormSrgb` for SDR, `Rgba16Float` for HDR). Mismatches are rejected, not silently converted. The foreign renderer is responsible for producing content in the correct format. When Lumina switches modes (e.g., SDR → HDR), a `ViewportEvent::Reconfigure { size, format }` notifies the foreign renderer to recreate its texture.
