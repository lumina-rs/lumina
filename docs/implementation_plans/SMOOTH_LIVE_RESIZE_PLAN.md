# Smooth Live Resize Plan

**Status: PHASES 1–2 IMPLEMENTED & VERIFIED ON MACOS (2026-12-23); PHASES 3–4 PENDING (Linux/Wayland & Windows verification).**

- **Phase 1 (macOS baseline on unmodified `main`):** `lumina-ui/examples/resize_ruler.rs` + real OS corner-drag `screencapture -v` frame decoder measured **88/89 moving frames with wobble (98.9%)**, max mismatch **13 logical px** (`avg 8.1 px`), with `cell_step` stretching/squishing `11.80–12.23 px` (expected `12.00 px`).
- **Phase 2 (implemented & verified on macOS):**
  - AppKit spike confirmed `NSView::setLayer(CAMetalLayer)` turns `WinitView` layer-hosting (`delegate = nil`, `contentsScale = 1.0`, `drawRect:` disabled); isolated the two narrow `unsafe` calls (`AppKitWindowHandle::ns_view` ref cast + `CALayer::sublayers` read) in `crates/lumina-macos-shell` (`unsafe_code = "deny"`, zero exported `unsafe fn`) while keeping `lumina` `unsafe_code = "forbid"`.
  - Added `Renderer::{set_transactional_present, is_transactional_present, is_in_live_resize, sync_live_resize}`, `PlatformBackend::{is_in_live_resize, set_transactional_present}`, `ActivityState::clear_pending`, synchronous resize rendering in `AppLoop` and `lumina-ui` (`RunnerState::render_frame`), and immediate transactional-present reset in `about_to_wait`.
  - **After-fix macOS verification:** **0/88 moving frames with wobble (0.0%)**, max mismatch **0 px** (`err=(0, 0)`, `cell_step=12.00 px` on every moving frame); `widgets_demo` steady-state `submit` p50 unchanged (`427 µs` before drag → `440 µs` after drag, 0.0% idle damage).
- **Remaining:** Phase 3 Wayland/X11 live-drag verification on Linux; Phase 4 bounded Windows D3D12/DirectComposition spike.

## Problem

During an interactive window resize, the window *frame* (drawn by the OS) and the
window *content* (drawn by us) must change size on the same display refresh, or the
user sees them slide against each other — the "wobble" every GUI stack fights.
Programmatic resize (the devtools `resize` tool) is already correct end-to-end; this
plan is about the interactive drag, which runs inside platform modal loops with
different synchronization contracts per OS.

The structural cause: our GPU pipeline is deliberately asynchronous (queue → submit →
present later), while frame/content agreement is an atomicity requirement. Each
platform offers a different escape hatch, and each must be adopted explicitly:

- **macOS**: present inside the CoreAnimation transaction
  (`CAMetalLayer.presentsWithTransaction` + `waitUntilScheduled`), rendering
  synchronously when AppKit resizes the view.
- **Windows**: flip-model swapchains bypass the DWM redirection surface, so content
  desynchronizes from the frame by design; mitigations are DirectComposition or
  swap-effect fallbacks, neither freely exposed through wgpu today.
- **Wayland**: the `configure`/`ack_configure` protocol is atomic by design; correct
  behavior falls out if we commit a matching buffer per configure (winit handles the
  ack; we must not present stale-sized buffers).

## Current state (verified 2026-07-19)

- Runner resize path (`lumina-ui/src/app.rs`): `WindowEvent::Resized` (:1537)
  reconfigures the surface via `renderer.resize()` immediately and stores
  `pending_resize`; layout/rebuild happens at the next `RedrawRequested` (:1694).
  A `rendering` re-entrancy flag guards macOS's `frame_did_change` →
  nested-`Resized`-during-render behavior (:1006). So content for a new size lags
  the frame event by at least one scheduled redraw — winit's redraw scheduling
  inside the AppKit live-resize modal loop decides how visible that is.
- Presentation (`lumina/src/backend/renderer.rs`): default present mode is
  **Mailbox** (`PresentationMode::default`, tested at :3958); acquire at :2042;
  `Frame::present()` at :3555 submits and presents unconditionally — there is no
  live-resize-aware path anywhere in the crate.
- **The macOS lever already exists in our dependency tree.** wgpu-hal 29's Metal
  backend reads `presentsWithTransaction` from the `CAMetalLayer` **per drawable
  acquire** (`wgpu-hal-29.0.3/src/metal/surface.rs:185`) and, when set, presents
  transactionally: commit → `waitUntilScheduled()` → `drawable.present()`
  (`src/metal/mod.rs:611-620`). This is exactly the known-good recipe (Tristan
  Hume's MetalTest; Avalonia PR #17415 toggles the same flag dynamically). We do
  not need to fork or patch wgpu — we need to set one property on the layer, and
  wgpu honors it on the very next frame.

## Design

One principle from prior art: **the transactional path is a resize mode, not a
steady state.** `waitUntilScheduled` de-pipelines the GPU (CPU blocks until the
command buffer is scheduled), which costs throughput. Enable it when a live resize
begins; restore normal pipelined presentation when it ends. Avalonia, Zed, and
Tristan's demo all converge on this toggle.

### Phase 1: Measurement harness (build the test before the fix)

The "smooth resize test" is only a test if it produces a verdict. All pieces build
on the existing MCP tooling:

1. **`drag_resize` MCP action** (lumina-devtools): drive a *real* interactive
   resize with enigo — press on the window edge/corner (position derived from
   `RequestWindowInfo`: origin + content size + a small inset), drag in ~10 px
   steps with short delays, release. Unlike the `resize` tool (programmatic,
   no modal loop), this enters genuine AppKit live resize.
2. **`resize_ruler` example** (lumina-ui): renders its own layout size as
   machine-decodable pixels (corner markers at exact content extents + a large
   binary size readout). Any frame where decoded content size ≠ window frame
   size is a wobble frame.
3. **Recording + scoring script** (scratch tooling, not shipped): `screencapture -v`
   (or `xcrun simctl io` equivalent) during a scripted `drag_resize`, then frame
   extraction and marker decoding. Metric: wobble-frame count / total frames.
4. Record the **baseline** on current main. This number is the acceptance gate
   for everything below.

Exit criteria: baseline wobble metric recorded for form_demo and resize_ruler on
macOS; harness runs from one script.

### Phase 2: macOS transactional present

1. **Layer access** (lumina): at surface creation the Renderer holds the winit
   window; obtain the `CAMetalLayer` wgpu attached to the `NSView` (via
   `objc2`/`objc2-quartz-core`, `view.layer()` downcast). If retrieval proves
   fragile, fall back to creating the layer ourselves and handing it to wgpu via
   `SurfaceTargetUnsafe` so we own the handle outright. New API:
   `Renderer::set_transactional_present(bool)` — sets `presentsWithTransaction`
   on the layer; no-op on non-metal targets. Rustdoc states the cost model
   (de-pipelined present; resize-time only).
2. **Live-resize detection** (spike, then wire): winit 0.30 exposes no
   started/ended-live-resize events. Preferred: query `NSWindow.inLiveResize`
   (objc2) on each `Resized`; toggle the flag on when it first reads true, off on
   the first frame after it reads false. Fallback if the query misbehaves:
   hysteresis — enable on `Resized`, disable after ~200 ms without one.
3. **Synchronous render on resize** (lumina-ui): extract the `RedrawRequested`
   body into `render_frame()` and, when `inLiveResize` is true, call it directly
   from the `Resized` handler instead of waiting for a scheduled redraw — the
   AppKit contract is "draw before the callback returns." The existing
   `rendering` flag already guards re-entrancy; `pending_resize` consumption
   moves with the extraction.
4. **Present-mode note**: keep Mailbox; the transactional path bypasses normal
   drawable pacing while active. If artifacts persist, experiment with forcing
   Fifo during live resize only (cheap to test once the harness exists).

Exit criteria: wobble metric ≈ 0 on the harness; no measurable steady-state frame
cost when not resizing (compare `get_frame_stats` before/after); interactive feel
verified by hand.

### Phase 3: Wayland/X11 verification (expected cheap)

Run the Phase 1 harness on Linux. Wayland should already be near-correct through
winit's configure/ack handling — verify we never present a stale-sized buffer
after `Resized` (the Phase 2 synchronous-render restructuring likely covers this).
X11 is best-effort; record the numbers, fix only obvious ordering bugs.

### Phase 4: Windows spike (bounded, outcome may be "documented limitation")

wgpu's D3D12 backend uses flip-model swapchains; the classic fix (drop to
`DXGI_SWAP_EFFECT_SEQUENTIAL` into the redirection surface during
`WM_ENTERSIZEMOVE`) is not reachable through wgpu's public surface API. Spike, in
order:

1. DirectComposition: can we target a composition visual through wgpu 29's surface
   creation on our winit window, and does DWM then keep frame/content atomic
   during resize?
2. Latency mitigation only: minimum frame latency + synchronous render on
   `Resized` (Phase 2's restructuring) to shrink, not eliminate, the stretch.

Timebox the spike; if neither path clears the bar, document the limitation with
the measured wobble number and revisit when wgpu grows the hooks (upstream issue
worth filing either way).

## Risks

- **wgpu behavior drift**: the per-acquire flag read is an implementation detail
  of wgpu-hal's Metal backend, not a documented contract. Pin the observation to
  the vendored version in a comment, and add a harness run to the upgrade
  checklist for wgpu bumps.
- **`waitUntilScheduled` stalls**: acceptable during resize by design; the Phase 2
  exit criteria explicitly check the flag never sticks on.
- **Layer retrieval fragility**: mitigated by the owned-layer fallback in 2.1.
- **winit modal-loop event timing**: redraw delivery inside live resize has a
  history of platform quirks (winit #3644); the synchronous-render change (2.3)
  reduces our dependence on scheduled redraws precisely for this reason.

## Non-goals

- Perfect Windows parity in the first pass (Phase 4 is a spike with an honest
  exit).
- wasm: the browser compositor already presents canvas resizes atomically with
  layout; nothing to do.
- Touch-driven or programmatic-animation resize smoothing — programmatic resize
  does not enter the modal loop and is already handled.

## References

- Raph Levien, "The smooth resize test" — the framing and per-platform survey.
- Tristan Hume, "Glitchless Metal Window Resizing" — the
  `presentsWithTransaction` + `waitUntilScheduled` recipe wgpu-hal implements.
- Avalonia PR #17415 — dynamic toggling precedent.
- Wayland xdg-shell `configure`/`ack_configure` — the atomic-resize contract.
