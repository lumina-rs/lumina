# Embedded DRM/KMS Route: Not Yet Possible

**Date:** 2026-09-06
**Scope:** User Story 5 (Embedded Kiosk Developer) in `docs/reference/user_stories.md`
**Tracking:** [lumina-rs/lumina#3](https://github.com/lumina-rs/lumina/issues/3)

User Story 5 describes a touch UI running on a DRM/KMS framebuffer with no
display server, taking input from evdev. That route cannot be exercised today,
on any hardware. The blocker is software, not a missing board.

## What blocks it

### 1. The `platform-drm` feature does not compile

```
cargo check --example kiosk_demo --features platform-drm
error: could not compile `lumina` (lib) due to 29 previous errors
```

The code in `src/platform/drm/` and `src/platform/input/` was written against
older crate APIs than the ones pinned in `Cargo.toml` (drm 0.15, evdev 0.13,
gbm 0.18). CI excludes `platform-drm`, `platform-gbm`, `platform-full`,
`embedded`, and `embedded-minimal` for this reason. The errors fall into three
groups:

| Group | Files | Symptoms |
|-------|-------|----------|
| drm 0.15 API drift | `drm/device.rs`, `drm/modesetting.rs`, `drm/buffer.rs` | Handle tuple fields are private; `From<u32>` for handles is gone; `DumbBuffer::pitch()` renamed; `Interface::EDP` removed; `libc` not imported |
| evdev 0.13 API drift | `input/evdev.rs` | `AbsoluteAxisType`, `RelativeAxisType`, `Key`, `InputEventKind`, and `InputEvent::kind()` no longer exist under those names |
| Borrow-checker errors | `drm/buffer.rs`, `input/touch.rs`, `input/evdev.rs` | `self.width`/`self.stride` used while mutably borrowed; `*self` borrowed mutably twice |

The third group fails on every compiler version, which means this code has
never been compiled against the pinned crates. The mock-backed tests in
`tests/platform/` do not cover it either, because the library itself does not
build with the feature on.

### 2. Nothing connects the renderer to a DRM display

Even once it builds, the DRM path presents only CPU-filled pixels:

- `examples/platform/kiosk_demo.rs` draws rectangles with `DumbBuffer::fill_rect`
  and page-flips them. No `View`, no `Renderer`, no text.
- `GbmBuffer` exists behind `platform-gbm`, but the wgpu side is a placeholder
  comment (`buffer.rs`: "integration with wgpu would go here"). There is no
  surface, swapchain, or import path from a wgpu texture to a DRM framebuffer.

So a lumina-ui widget tree cannot reach a DRM display through any API in the
crate. The story's "60fps scrolling" and "resolution independence" claims are
about the wgpu renderer, which is unreachable from this route.

## What it takes to open the route

1. **Port the platform code to the pinned crates** and fix the borrow errors.
   Then fold the excluded features back into CI's `cargo hack` run.
2. **Wire the renderer to the display.** First cut: render through the headless
   backend (`src/backend/headless.rs`, which already does GPU render plus
   `read_pixels`) and copy the result into a `DumbBuffer` each frame. That is a
   full-frame CPU copy, but it proves the route end to end with widgets, text,
   and touch. Second cut: import a `GbmBuffer` into wgpu for zero-copy
   presentation.
3. **Drive `ViewTree` from `InputProcessor`.** Map evdev pointer, key, and
   touch events onto the event types the tree already handles for winit.

Step 1 is roughly a day. Step 2's first cut is small once step 1 lands. Only
then does hardware add information.

## What hardware proves what

None of the above needs a board. Once the route builds and presents widgets:

| Hardware | Proves | Does not prove |
|----------|--------|----------------|
| HDMI + USB capacitive touch panel on a desktop's secondary GPU output, run from a TTY | DRM modesetting and page flip, evdev multi-touch, gestures, 480p-class layout | ARM64, constrained RAM, embedded GPU drivers |
| Raspberry Pi 4 (the board `BUILDROOT_INTEGRATION.md` targets) plus the same panel | Everything above plus ARM64, RAM budget, V3D via `embedded,gles`, Buildroot/Yocto image | Nothing further for this story |

The desktop route needs a GPU the compositor is not presenting on, membership
in the `video` and `input` groups, and a virtual console. The DRM driver must
support dumb buffers (amdgpu and i915 do; the proprietary NVIDIA driver is
unreliable here).

## Related documents

- `docs/analyses/USER_STORY_API_AUDIT.md` — Story 5 rows link back here.
- `docs/reference/CROSS_COMPILATION.md` — build and deploy steps that apply
  once the route works.
- `docs/reference/BUILDROOT_INTEGRATION.md` — Pi 4 image configuration.
