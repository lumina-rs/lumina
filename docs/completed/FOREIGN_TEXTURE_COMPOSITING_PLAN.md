# Foreign Texture Compositing Plan

> **Status:** COMPLETE (Phase 1 in `lumina`, Phase 2 in `lumina-ui` `b4982c5`).
> A foreign texture is the image of the view or quad that shows it, on every render path.
> `lumina-ui` ships `foreign_viewport(ForeignTextureId)` (`ForeignViewport`) and interactive
> `canvas(&GpuCanvas).on_input(...)` sharing `ViewportEvent`, plus `SetupContext` /
> `ForeignTextureUpdater` handles for same-frame texture resize and `on_pre_render` hooks.
> (`foreign_viewport` was chosen over `viewport()` because `lumina_ui::viewport()` already
> exists for responsive window sizing.)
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

The foreign renderer and Lumina share the same `wgpu::Device`. The foreign renderer writes to a GPU texture. Lumina samples that texture as the image of the view (or quad) that shows it, in the SDF pipeline every quad goes through — so it is clipped, rounded, faded, ordered and transformed like any other content. No CPU readback. No pixel copies.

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
│  │   2. Lumina draws shell; a quad samples the shared texture   │  │
│  │   3. Single queue.submit([foreign_cmds, lumina_cmds])        │  │
│  └──────────────────────────────────────────────────────────────┘  │
│           │                                                       │
│           ▼                                                       │
│       wgpu Surface → Screen                                       │
└──────────────────────────────────────────────────────────────────┘
```

### Why Shared Device, Not Subsurfaces

Subsurfaces (Wayland `wl_subsurface`, macOS `CALayer`, Orbital surfaces) are a platform-specific optimization. Shared-device compositing is the **universal** approach — it works everywhere wgpu runs with zero platform integration.

A backend can later promote a viewport to a native subsurface for multi-process isolation, but that's an enhancement layered over the same API. App code doesn't change:

```rust
// Same API regardless of backend strategy
viewport(content_texture)
    .on_input(|event| engine.handle_input(event))
    .flex(1.0)
```

---

## Current State

### As Built (lumina)

| Piece | Where |
|-------|-------|
| `ForeignTextureId`, `ForeignTextureError` | `api/foreign_texture.rs` |
| `TextureManager::register_foreign` / `update_foreign` / `unregister_foreign` / `is_foreign` | `backend/textures/foreign.rs` |
| `Renderer` and `HeadlessContext` wrappers (`register_foreign_texture`, …) | `backend/renderer.rs`, `backend/headless.rs` |
| `View::foreign_texture`, `Quad::foreign_texture` | `api/view.rs`, `api/quad.rs` |
| `on_pre_render` frame sync hook | `backend/renderer.rs` |
| Content caches refuse foreign content | `ViewTree::has_foreign_textures`, `layer_filter_cache_key` |

### Phase 2 As Built (`lumina-ui` `b4982c5`)

| Piece | Where |
|-------|-------|
| `ForeignViewport`, `foreign_viewport()`, `ViewportEvent` (`#[non_exhaustive]`), `ViewportScrollEvent`, `ViewportMagnifyEvent`, `ViewportResizeEvent`, `ViewportConfig` | `lumina-ui/src/widgets/viewport.rs` |
| Interactive `Canvas` (`canvas(&GpuCanvas).on_input(...)`, `.role()`, `.cursor()`, `.focusable()`, `.accepts_ime()`) | `lumina-ui/src/widgets/canvas.rs` |
| `ForeignTextureUpdater`, `SetupContext::{device_arc, queue_arc, register_foreign_texture, update_foreign_texture, unregister_foreign_texture, on_pre_render, foreign_textures}`, `AppContext::foreign_textures()` | `lumina-ui/src/app.rs`, `src/app/headless/runner.rs` |
| CPU & Metal GPU harness tests + interactive demo | `tests/test_harness_suite/interactive_viewport.rs`, `tests/test_harness_gpu_suite/interactive_viewport_gpu.rs`, `examples/interactive_viewport_demo.rs` |

---

## Phase 1: ForeignTexture Primitive (Lumina)

### 1.1 A foreign texture is a texture binding

`ForeignTextureId` names an entry in the `TextureManager`, in the same id
space and with the same bind group layout as the textures Lumina owns — so
any quad can sample it, and every render path already knows how. What the
manager holds is the application's `Arc<wgpu::TextureView>`; it never writes,
resizes or frees the texture.

### 1.2 Registration

```rust
impl Renderer<'_> {
    pub fn register_foreign_texture(&mut self, view: Arc<wgpu::TextureView>)
        -> Result<ForeignTextureId, ForeignTextureError>;
    pub fn update_foreign_texture(&mut self, id: ForeignTextureId, view: Arc<wgpu::TextureView>)
        -> Result<(), ForeignTextureError>;
    pub fn unregister_foreign_texture(&mut self, id: ForeignTextureId)
        -> Result<(), ForeignTextureError>;
}
```

The view alone is enough: size, format, usage and sample count come from
`view.texture()`. Registration checks what sampling needs and names what is
missing — `TEXTURE_BINDING` usage, a single-sampled 2D texture, and a format
sampled in linear light (`Rgba8UnormSrgb`, `Bgra8UnormSrgb` or `Rgba16Float`).
The bind group is built at registration and rebuilt by `update`.
`HeadlessContext` has the same three methods; `Compositor` users call the
`TextureManager` methods directly.

### 1.3 Compositing

There is no compositing step of its own. `View::foreign_texture(id)` sets the
view's image to the texture (`texture_mix` 1, `ImageFit::Fill`), and
`Quad::foreign_texture(id)` does the same for hand-built quads. The quad is
drawn wherever its view falls in paint order — between the siblings before
and after it, under the clips of its ancestors (scissor, stencil, rounded
alpha mask), inside fades, filters, scroll containers, transition screens and
RTT trees. Sized to the view's physical pixels, a texture is copied 1:1.

Content caches would freeze a texture its producer redraws without Lumina's
knowledge, so none holds one: a tree with a foreign view bypasses the
whole-frame caches (`ViewTree::has_foreign_textures` in
`should_bypass_content_caches`), a transition screen showing one is never
snapshotted, and a filter layer sampling one has no cache key.

### 1.4 Frame Synchronization

```rust
impl Renderer<'_> {
    pub fn on_pre_render<F>(&mut self, callback: F)
    where
        F: FnMut(&wgpu::Device, &wgpu::Queue) -> Option<wgpu::CommandBuffer> + 'static;
}
```

A returned command buffer is submitted before Lumina's own in the same
`queue.submit()`, so the texture is written before any quad samples it.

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

Built in lumina: `View::foreign_texture(id)` (Phase 1.3). The widget builds on
it; its layout box is where the texture lands.

### 2.4 Z-Order and Clipping

These fall out of the primitive: a foreign view is a quad in paint order, so a
dropdown over the viewport draws over it and a scroll container clips it,
exactly as for an image. One limit is shared with every image: inside a
rounded `Overflow::Hidden` ancestor on the clipped path, the alpha mask's
pooled target stretches its content over a power-of-two texture, so the
texture is resampled rather than copied 1:1.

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
        .register_foreign_texture(web_texture.view())?;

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

| Phase | Work | Where | Status |
|-------|------|-------|--------|
| 1.1–1.4 | Foreign texture binding, registration, quad sampling, frame sync | lumina | Done |
| 2.3 | `View::foreign_texture()` | lumina | Done |
| 2.1 | `foreign_viewport()` widget & interactive `canvas()` | lumina-ui | Done (`b4982c5`) |
| 2.2 | Input forwarding, `ViewportEvent`, `ForeignTextureUpdater` & `SetupContext` hooks | lumina-ui | Done (`b4982c5`) |

---

## Design Decisions

| Decision | Choice | Rationale |
|----------|--------|-----------|
| Sharing strategy | Shared wgpu::Device | Universal — works everywhere wgpu runs, no platform integration needed |
| Compositing | The texture is a quad's image in the SDF pipeline | One mechanism gives clips, paint order, fades, transforms and caching rules on every render path; a separate blit at a z-index got none of them on the clipped path |
| Texture ownership | App owns, Lumina borrows `Arc<TextureView>` | Lumina shouldn't manage foreign renderer lifecycles |
| Frame sync | `on_pre_render` callback | Single `queue.submit()` guarantees ordering without fences |
| Bind groups | Eager at registration, in the `TextureManager` | Same id space and layout as owned textures; no per-frame allocation |
| Input model | Forward all events, let foreign renderer handle | Lumina can't interpret foreign content semantics |
| Subsurface promotion | Deferred | Keep core portable; platform optimization is opt-in |
| Color space / format | sRGB 8-bit or `Rgba16Float`, validated at registration | The shader works in linear light, which only these formats give on sampling; independent of Lumina's render target |

## Resolved Questions

1. **Color space / HDR** — The foreign texture is sampled, not copied, so its format need not match Lumina's render target: any of `Rgba8UnormSrgb`, `Bgra8UnormSrgb` or `Rgba16Float` decodes to linear light on sampling, and the SDF pipeline encodes for whatever it renders to. A plain UNORM texture would be read as linear and drawn too bright, so registration rejects it. Switching between SDR and HDR therefore does not force the foreign renderer to recreate its texture; `ViewportEvent::Reconfigure` is for size changes.
