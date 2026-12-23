# Host-Embedded Rendering Plan

> **Status:** Parts A & B **COMPLETE** (2026-12-23); Part C (GPU scanout & packed 16-bit output) remains **DEFERRED** pending `wgpu`/Vulkan external-memory interop feasibility and physical hardware profiling.
>
> - **Part A shipped:** `PlatformBackend`, `PlatformCapabilities`, `PlatformOutputReport`, `PlatformError` (`src/backend/platform_backend.rs`); internal `WindowDriver` enum collapsing `WinitDriver`, `WebDriver`, and `BackendDriver` (`src/backend/window_driver.rs`); `Renderer::{set_platform_backend, with_platform_backend, with_platform_backend_and_config, platform_capabilities, platform_backend, platform_backend_mut, apply_platform_output, sync_platform_output}`; explicit non-support warnings for unwired cursor/IME/accessibility.
> - **Part B shipped:** `SharedGpuResources`, `SharedGpuResourcesBuilder`, `SharedGpuResourcesStats`, `SharedFrameBatch` (`src/compositor/shared.rs`); shallow pipeline `.share()` with isolated per-compositor uniform slot pools and bind-group caches; `AtlasSlot<T>` sharing monochrome/color/MTSDF atlases; single pre-scanned baseline `fontdb::Database` with synchronized dynamic `load_font`; `CompositorBuilder::shared` + `CompositorError::IncompatibleSharedFormat`.
> - **Tests:** unit tests in `platform_backend`, `window_driver`, and `compositor::shared`, plus GPU integration tests in `tests/features/host_embedded.rs` (including the 16-compositor single-atlas acceptance test, single-encoder multi-scale batching test, and synchronized font loading).
> - **CLAUDE.md / AGENTS.md:** Implementation Status table updated so DRM/KMS is accurately described as CPU-copied presentation pending GPU scanout and on-device verification.
>
> **Problem:** Lumina's layering promises that the `Compositor` is a "universal
> foundation" usable by game engines, OS shells, and advanced users who own their own
> GPU context and window. The GPU-ownership half of that promise is real. The
> *window* half is not: `Renderer` stores a concrete `winit::window::Window` and a
> concrete `WinitState`, so a host that supplies its own native window surface gets
> rendering but no cursor, no IME, no accessibility, and no resize negotiation. The
> `PlatformBackend` trait that exists to solve this has no consumer anywhere in the
> tree. Separately, every `Compositor` instance allocates its own pipelines, instance
> buffers, and glyph atlas, so N instances on one device cost N× the GPU resources
> they need to.
>
> **Constraint:** This is guest-mode work. None of it may fork the app model or
> degrade the owned-window path — `AppLoop` + `Renderer::create_window` stays the
> ergonomic default, exactly as it is today. Platform divergence lives in drivers,
> never in application or widget code.

---

## Design Principles

1. **Drivers, not branches.** Lumina already abstracts IME behind `ImeEvent`
   (`src/api/ime.rs`) with a winit driver and a `WebIme` driver. Cursor already has
   two implementations — `WinitState::apply` (`src/backend/renderer.rs:1445`) and
   `web::cursor::apply_output` (`src/web/cursor.rs:49`) — selected by `#[cfg]`. The
   host-window case is a *third* driver behind the same interface, not a third
   `#[cfg]` arm.
2. **The trait already exists; finish it rather than invent one.**
   `PlatformBackend` (`src/backend/platform_trait.rs`) was designed for precisely
   this and its shape is right. It is unconsumed, not wrong.
3. **Sharing is opt-in and explicit.** A shared pipeline/atlas layer must be a named
   type the host constructs and passes in, not an implicit global. Two compositors
   sharing resources is a decision the host makes, with the lifetime consequences
   visible in the signature.
4. **Guest mode fails loudly, never silently.** A host backend that cannot provide
   IME should report that it cannot, not quietly drop keystrokes. Until a capability
   is wired, its absence must be observable.
5. **Never a CPU fallback.** Part C exists because the DRM path is currently CPU
   composition. The fix is a GPU scanout bridge, not a faster CPU blit.

---

## Current State

### What already works in our favor

| Piece | Status | Evidence |
|---|---|---|
| Compositor borrows the GPU | Done | `Compositor::new` takes `Arc<wgpu::Device>`/`Arc<wgpu::Queue>` (`src/compositor/compositor.rs:196`); `from_device` documents the engine-owns-context case (`:1029`) |
| Surface creation is not winit-bound | Done | `Renderer::new` takes `impl Into<wgpu::SurfaceTarget<'window>>` (`src/backend/renderer.rs:535`) — any `raw-window-handle` implementor works |
| Pipeline cost is already tunable | Done | `CompositorBuilder::prewarm(PipelineSet::MINIMAL)` / `skip_prewarm()` |
| Pacing works without owning the loop | Done | `FramePacer` (`src/engine/pacer.rs`) via `observe_window_event`/`observe_frame_result`/`decide` |
| Two-driver precedent for cursor and IME | Done | `src/platform/winit.rs` + `src/web/cursor.rs`, `src/web/ime/` |
| `PlatformBackend` trait shape | Designed | `create_surface`, `poll_events`, `request_redraw`, `size`, `scale_factor`, `set_cursor_visible`, `set_title`, `is_valid` |
| GBM buffer allocation | Partial | `GbmBuffer::new` allocates a scanout BO (`src/platform/drm/buffer.rs:269`) |

### The gaps

**A. `PlatformBackend` has no consumer.** `grep` finds it only at `src/lib.rs:264`
(re-export) and `src/backend/mod.rs:114` (doc). No `Renderer` or `Compositor`
constructor accepts a `dyn PlatformBackend`. It ships with a mock and unit tests and
nothing that calls it. Its documented motivating consumer (Redox/Orbital) has been
retired, so nothing has pulled on it.

**B. The window coupling surface is small but concrete.** Every use of
`self.window` in `Renderer` reduces to five capabilities:

| Capability | Site | On `PlatformBackend` today |
|---|---|---|
| Redraw wake | `renderer.rs:1639`, `:1720` | ✅ `request_redraw` |
| Size + scale | `window_content_origin` `:918` | ✅ `size`, `scale_factor` |
| Screen position | `window_content_origin` `:918` | ❌ missing |
| Resize request | `request_inner_size` `:937` | ❌ missing — **the critical one for plugin hosts** |
| Cursor icon + IME state | `platform_state.apply` `:1445`, `:1461` | ⚠️ only `set_cursor_visible` |
| Accessibility event forwarding | `bridge.process_event(window, …)` `:1431` | ❌ missing (AccessKit binds winit directly) |

The blocker is the field type: `platform_state: crate::platform::winit::WinitState`
(`renderer.rs:435`) is concrete, so there is no seam to swap.

**C. Per-instance GPU cost.** `CompositorResources` holds, per compositor:
`sdf_pipeline`, `blit_pipeline`, `render_targets`, four `InstanceBuffer`s
(`background`/`foreground`/`solid_region`/`rtt`), `materials`, `gradients`,
`polygons`, `styles`, and their bind groups — plus a glyph atlas sized by
`glyph_atlas_size`. `from_device` (`compositor.rs:1029`) constructs all of it fresh.
wgpu deduplicates shader *modules* internally, but pipeline objects, buffers, and
atlas textures are real allocations. Forty guest instances on one device pay forty
times for resources that are byte-identical across them.

**D. The DRM path never reaches the GPU.** `DumbBuffer::new` hardcodes
`DrmFourcc::Argb8888` at 32bpp (`src/platform/drm/buffer.rs:83`) and exposes a
CPU mapping (`data_mut() -> &mut [u8]`, `clear(color: u32)`). `GbmBuffer` allocates
a BO and stops — `buffer.rs:244` reads `// (integration with wgpu would go here)`.
So DRM/KMS today is modesetting plus page-flip plus CPU-drawn framebuffers. No
GPU→scanout path exists. CLAUDE.md lists "Platform Integration (DRM/KMS, evdev,
desktop features)" under **Complete**; for the DRM half that is not accurate and
should be corrected as part of this work.

**E. No sub-32bpp output anywhere.** Formats in the tree are `Rgba8UnormSrgb`,
`Bgra8Unorm(Srgb)`, `Rgba16Float`, `Rgb10a2Unorm`. `ReadbackBuffer` hardcodes 4
bytes per pixel (`src/backend/readback.rs:39-41`). Panels driven over SPI or
parallel buses want RGB565; there is no packed-16-bit render target, readback, or
conversion.

---

## Part A — Host-window driver

Give `Renderer` a window seam so a host-supplied native surface gets the same
cursor, IME, resize, and accessibility behaviour as an owned winit window.

### Changes

1. **Extend `PlatformBackend`** with the four missing capabilities identified in
   gap B: `position() -> Option<(i32, i32)>`, `request_inner_size(w, h) -> bool`,
   `apply_platform_output(&mut self, &PlatformOutput)`, and an accessibility hook.
   Give each a default implementation that reports non-support, so existing
   implementors keep compiling and an unwired capability is observable rather than
   silently inert (Principle 4).
2. **Introduce `WindowDriver`** as the internal seam `Renderer` holds in place of
   `Option<Arc<winit::window::Window>>` + `WinitState`. Three implementors:
   `WinitDriver` (wraps today's `WinitState`, zero behaviour change),
   `WebDriver` (wraps `web::cursor` + `WebIme`, replacing the `#[cfg]` arms at
   `renderer.rs:1445-1470` with a driver selection), and `BackendDriver`
   (forwards to a `dyn PlatformBackend`).
3. **Add `Renderer::with_platform_backend`** alongside `set_window`, taking a
   `Box<dyn PlatformBackend>` and installing a `BackendDriver`.
4. **Decide the AccessKit story explicitly.** `accesskit_winit` binds a winit
   window, so a host backend cannot reuse it. Either gate a11y off for
   `BackendDriver` with a startup warning, or route through the
   platform-agnostic `accesskit` adapter. This needs a decision before Slice A.2;
   it is the one place Part A may grow.

### Slices

- **A.1** — `WindowDriver` trait + `WinitDriver`, `Renderer` migrated to hold it.
  Pure refactor: no behaviour change, existing tests must pass unmodified.
- **A.2** — `WebDriver`, collapsing the wasm `#[cfg]` arms into the driver.
- **A.3** — `PlatformBackend` extensions + `BackendDriver` +
  `with_platform_backend`, behind the existing `platform-trait` feature.

### Out of scope for Part A

Event-loop integration. A host owns its loop and already has `FramePacer` for
pacing; `AppLoop` stays winit-only and native-only as documented.

---

## Part B — Device-shared compositor resources

Let N compositors on one `wgpu::Device` share what is genuinely identical.

### What is shareable vs. not

| Resource | Shareable | Why |
|---|---|---|
| `sdf_pipeline`, `blit_pipeline` | ✅ | Keyed only by `(device, surface_format)` |
| Glyph / SDF atlas | ✅ | Content-addressed by glyph; sharing raises hit rate |
| `materials`, `gradients`, `polygons`, `styles` | ⚠️ | Shareable in principle, but IDs are per-compositor indices today — sharing requires a global ID space. **Defer.** |
| Instance buffers (`background`/`foreground`/…) | ❌ | Per-frame, per-instance, single-writer by design (see `completed/GPU_BUFFER_OWNERSHIP.md`) |
| `render_targets` | ❌ | Sized per surface |

### Changes

Introduce `SharedGpuResources`, holding the pipeline set and the glyph atlas, built
once per `(device, format)` and passed to `CompositorBuilder::shared(…)`. Absent it,
a compositor builds its own exactly as today — sharing is opt-in (Principle 3).

Material/gradient/polygon/style sharing is explicitly **deferred**: it requires a
global ID allocator: IDs are handed out by `cache.get_or_insert(mat)` inside the
`Style → QuadInstance` conversion (`src/api/quad.rs:679`), so a shared cache changes
what every quad in the tree records. Pipelines and the atlas are where the
per-instance cost concentrates and they need no ID redesign.

### Acceptance

A test constructing 16 compositors on one device with `SharedGpuResources`
allocates one pipeline set and one atlas, and renders output identical to 16
independent compositors.

---

## Part C — GPU scanout and packed output

**This part is separable and substantially larger than A and B. It should probably
be its own plan; it is recorded here because the audit surfaced it and because gap D
contradicts a status claim in CLAUDE.md.**

Two independent problems hide under "embedded display support":

1. **GPU→scanout.** Bridge `GbmBuffer` to wgpu so composition reaches a DRM
   framebuffer without a CPU round-trip. On Linux this means importing the BO as
   external memory — which is a wgpu/Vulkan interop question, and may not be
   expressible through safe wgpu today. **That feasibility question must be answered
   before any of Part C is scheduled.** If wgpu cannot express it, the honest
   outcome is to say so and scope DRM/KMS down, not to keep a CPU path labelled
   complete.

2. **Packed 16-bit output.** Panels on SPI/parallel buses want RGB565 and are often
   not DRM devices at all — the realistic path is headless render → readback →
   pack → push over the bus. That needs a packed readback in
   `src/backend/readback.rs` (today hardcoded to 4 bytes per pixel) and a
   conversion. This is independent of (1) and much smaller.

**Immediately actionable regardless:** correct the Implementation Status table in
CLAUDE.md so DRM/KMS is not listed as complete while it is a CPU composition path.

---

## Testing

- **A.1/A.2** are refactors: the existing suite passes unmodified, and
  `cargo test --features testing` output is byte-identical before and after.
- **A.3**: extend the existing `MockBackend` in `platform_trait.rs` to record
  `PlatformOutput` application, and assert cursor/IME/resize requests reach it.
  A mock backend cannot create a real surface, so this stays a unit test.
- **B**: allocation-count test described under Part B acceptance, plus a golden
  comparison proving shared-atlas text renders identically to per-instance.
- **C**: not scheduled until the wgpu interop feasibility question is answered.
- Golden tests are unaffected by A and B by construction — if any golden moves,
  the refactor changed behaviour and is wrong.

---

## Phase ordering and risk

**Order:** A.1 → A.2 → B → A.3 → (C, gated on feasibility).

A.1 and A.2 are pure refactors that pay for themselves by collapsing the existing
`#[cfg]` cursor/IME split, so they are worth doing on their own merits even if A.3
never ships. B is independent of A and can land in parallel. A.3 is placed after B
because a host embedding N instances wants both, and B has no unknowns.

**Risks:**

- *AccessKit on non-winit hosts* (Part A, gap noted above) is the one genuine
  unknown in A. It is confined to A.3 and has a clean fallback: gate a11y off with
  a loud warning.
- *Refactor drift* — A.1 touches a heavily-used struct field. Mitigation is the
  standard rule: copy first, adapt second, output identical before and after.
- *Part C feasibility* — wgpu may not express GBM import safely. This is the reason
  C is gated rather than scheduled, and the reason it should not block A or B.

## See Also

- `completed/GPU_BUFFER_OWNERSHIP.md` — why instance buffers are single-writer and
  therefore not shareable
- `ANDROID_SUPPORT_PLAN.md` — the same driver-not-branches pattern, applied to a
  platform rather than a host
