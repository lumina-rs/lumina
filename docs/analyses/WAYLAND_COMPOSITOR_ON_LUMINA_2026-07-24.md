# Building a Wayland Compositor on Lumina

**Date:** 2026-07-24 · **Status:** Thought exercise — not a commitment to build

A study of what a third party would face if, after Lumina's release, they set
out to build a Linux display server — a desktop shell in the Hyprland /
GNOME Shell / COSMIC sense — using Lumina as the render substrate. Written as
a handoff: the intended reader is someone outside this repo deciding whether
the idea is worth their year.

It is a point-in-time snapshot. See [Verification basis](#verification-basis)
for what was actually checked and when.

## Placing the question

"Running Lumina on a Linux display" spans three rungs with very different
readiness:

| Rung | What it is | Status |
|---|---|---|
| 1 | An app in an existing X11/Wayland session | **Works today** — `AppLoop` (`src/app_loop.rs`) + lumina-ui's `App::run()` |
| 2 | Kiosk / no-WM fullscreen on bare KMS | **Half-built** — display bringup exists, nothing connects wgpu to it |
| 3 | A display server hosting other clients | **This document** |

Rung 3 inherits rung 2's blocker on bare metal, because a display server must
own the display. The nested path (below) sidesteps that entirely for a long
while, which is why rung 3 is more approachable today than rung 2 is.

## Division of labor

The builder is not writing a compositor *with* Lumina. They are writing the
protocol and policy half and letting Lumina be the render half.

| Their crate + Smithay | Lumina |
|---|---|
| `wl_compositor`, `xdg-shell`, `wl_seat`, `wl_output` | Scene graph, layout, SDF shapes, text |
| dmabuf / shm client buffer management | Effects: blur, layer filters, shadows, refractive glass |
| udev, libseat, VT switching, DRM session, plane assignment | Springs, transitions, damage tracking |
| Focus policy, tiling rules, keybindings, xkb state | Window chrome and the entire look |

The reason to do this rather than use wlroots or Smithay's own renderer: today
every compositor author hand-rolls their effects in GLSL. Hyprland's blur is
bespoke, GNOME's is bespoke, each one re-derived and separately buggy. Lumina
already has correct linear-space backdrop blur, layer filters, stacked
shadows, shared-element transitions, and 240Hz spring physics, all under
golden tests. A compositor built on it writes protocol and policy and never
writes a shader.

That is the whole thesis. Everything below is about whether it survives
contact.

## What already lands in the builder's favor

Three things are better positioned than the surface API suggests.

### The unsafe boundary falls exactly where it should

Importing a client's dmabuf as a GPU texture requires raw Vulkan interop, and
that is unavoidably `unsafe`. It happens in *their* crate.
`Renderer::register_foreign_texture(view, size, format)`
(`src/api/foreign_texture.rs`) accepts a `wgpu::TextureView` — already safe by
the time Lumina sees it. Lumina's `#![deny(unsafe_code)]` never bends, and the
compositor author owns the one unsafe seam they were already obligated to own
as a display server.

This is worth stating plainly because it looks like a problem from a distance
and isn't one.

### The foreign-texture seam is built

Phase 1 of `implementation_plans/FOREIGN_TEXTURE_COMPOSITING_PLAN.md` has
landed: shared `wgpu::Device`, no CPU readback, and `View::foreign_texture(id)`
so externally-rendered content is a real View participating in layout,
z-ordering, and clipping.

Two parts of that plan were written for embedded browser viewports but read as
Wayland primitives:

- **§2.2 input forwarding** — a viewport consumes all pointer/keyboard events
  within its bounds and forwards them in viewport-local coordinates. That is
  Wayland input routing, arrived at independently.
- **§2.2 `Reconfigure`** — the foreign renderer is told when size or format
  changes and must recreate its texture. That is `xdg_surface.configure` in
  all but name.

### Day 1 needs no DRM work at all

A nested compositor — running as a Wayland client inside an existing session,
which is how compositors are actually developed regardless — needs only
`AppLoop`, a `Renderer`, and Smithay's winit backend. That path works today
with zero engine changes. Bare-metal KMS is a later port that inherits rung 2's
gap; it is not a prerequisite for learning whether the idea works.

## The central architectural problem

This is the finding that matters, and it is a design decision rather than a
pile of work.

The compositing entry point is:

```rust
// src/compositor/state.rs:692
pub fn insert_foreign_texture_quad(
    &mut self,
    view: std::sync::Arc<wgpu::TextureView>,
    dest_rect: [f32; 4],
    opacity: f32,
    z_index: f32,
)
```

A positioned blit (`Compositor::composite_foreign_textures`,
`src/compositor/compositor.rs:3865`) with opacity. No corner radius. No
`NodeTransform`. No layer filter. Not a source the backdrop sampler can read.

For the case it was designed for this is correct — a browser viewport *is* an
axis-aligned rectangle, and a rectangle is exactly what you want. Invert it for
a shell and the aim is roughly 90° off: now every window is a foreign texture,
and the entire reason to choose Lumina was that windows should have rounded
corners, cast real drop shadows, scale and fade through a workspace
transition, and be blurred by a panel floating above them.

**The missing primitive: foreign textures as a material source for the SDF
pipeline, not a blit layer.** A client buffer that can fill a rounded rect,
live under a `NodeTransform`, and be read by backdrop sampling.

This belongs in Lumina. It is not something a downstream crate should work
around, and a compositor that ships the workaround first will pay for it
permanently — the workaround is "your windows are plain rectangles," which is
the same as having no reason to use Lumina.

## Remaining gaps

Ordinary work, listed so nobody discovers it late.

| Gap | Where it stands |
|---|---|
| **Multi-output** | `Renderer<'window>` is one surface; `AppLoop` is one window. But `Compositor` borrows the GPU and render-to-texture exists, so N outputs over one device and one scene is more plausible than the window API implies. Per-output damage and pacing is the real work. |
| **Client damage** | `DamageTracker::mark_damaged(region)` (`src/engine/damage.rs:272`) is public, so `wl_surface.damage_buffer` has somewhere to land. Nothing feeds it today. |
| **Presentation timing** | `FramePacer` is the documented pacing seam (`observe_frame_result` / `decide`), and `DisplayConfig::page_flip` already requests `PageFlipFlags::EVENT` (`src/platform/drm/modesetting.rs:124`), so the flip timestamp exists. Connecting the two is `wp_presentation` feedback. |
| **Direct scanout** | A fullscreen game should reach a KMS plane and skip composition. Lumina's occlusion culling already computes "one opaque quad covers everything" — the same query that decides plane promotion. Unconnected. |
| **Color management** | Blend space derives from render format. Client buffers arrive in many formats and color spaces; HDR clients alongside SDR clients is unexplored. |
| **Fractional scale** | Per-output scale exists via winit on rung 1; no model for differing scales across simultaneous outputs. |

## Recommended first move

Build it nested — `foreign_texture` + Smithay + winit — and find out inside a
week whether the blit-vs-SDF limitation is as load-bearing as this document
argues. If client windows cannot have rounded corners with shadows, the project
has no reason to prefer Lumina over wlroots, and that is worth learning in week
one rather than month six.

Every other item on the gap list is work that can be scheduled. That one is a
fork in the road, and it gets much more expensive once there is a codebase
leaning on the answer.

## Verification basis

Checked against `main` at `bb66ff9` on 2026-07-24. Analyses are not maintained
— re-verify before relying on any of this.

- **Exists:** `src/api/foreign_texture.rs` (registration, `ForeignTextureId`,
  `View::foreign_texture`); `RenderBatch::ForeignTextureQuad` with z-ordered
  insertion; `Compositor::composite_foreign_textures`;
  `examples/integration/foreign_texture_demo.rs`;
  `DamageTracker::mark_damaged`; `FramePacer`; DRM `DisplayConfig` with
  modeset / `page_flip` / `wait_vblank`; evdev `InputProcessor` with
  keyboard, pointer, and multi-touch.
- **Absent:** any Wayland protocol code, dmabuf import, `wl_output` /
  multi-output model, libseat or logind session handling, udev hotplug,
  VT switching, xkb keymap translation, KMS plane assignment.
- **Rung 2 blocker, inherited:** nothing connects wgpu to a KMS scanout
  buffer. `src/platform/drm/buffer.rs:245` still reads "(integration with wgpu
  would go here)", and `examples/platform/kiosk_demo.rs` draws via CPU
  `fill_rect` into a dumb buffer — no `Renderer`, no `Compositor`.
