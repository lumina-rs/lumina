# Embedded DRM/KMS Route: Builds and Tested, Not Yet Run on a Device

**Date:** 2026-09-17 (replaces the 2026-09-06 "not yet possible" note)
**Scope:** User Story 5 (Embedded Kiosk Developer) in `docs/reference/user_stories.md`
**Tracking:** [lumina-rs/lumina#3](https://github.com/lumina-rs/lumina/issues/3)

User Story 5 is a touch UI on a DRM/KMS display with no display server, taking
input from evdev. The three software blockers are closed. What remains is
running it on a screen.

## What exists

| Piece | Where | How it is checked |
|-------|-------|-------------------|
| `platform-drm` / `platform-gbm` compile against drm 0.15, evdev 0.13, gbm 0.18 | `src/platform/drm/`, `src/platform/input/` | CI: `--all-features` check and clippy, `cargo hack --each-feature` with no exclusions |
| Renderer output on a DRM display | `DrmPresenter`: GPU render (`HeadlessContext`), `read_pixels`, `FrameMut::copy_from_rgba` into the off-screen `DumbBuffer`, page flip, wait for the flip event | Unit tests for byte order, stride padding, clipping. Hardware tests (`--ignored`) for buffer create/map/destroy |
| evdev into the tree | `EvdevDecoder` (SYN_REPORT framing, protocol-B slots, axis-range scaling) → `ViewTree::handle_evdev_event` | `tests/platform/linux.rs`: raw kernel event sequences through to `on_click` and typed characters |
| A real UI on the route | `examples/platform/kiosk_demo/`: Views, text, pressed transitions, tap targets | Compiles in CI; **never run on a display** |

On 2026-09-17 the `--ignored` hardware tests passed on an AMD iGPU
(`/dev/dri/card0`, amdgpu) with nothing connected: dumb buffer create, map,
write, destroy; GBM buffer creation; connector enumeration. Nothing that needs
a connected display (mode set, page flip, flip event) has run anywhere.

## Decisions

- **Presentation is by copy.** One GPU readback and one CPU pass per frame. The
  readback is RGBA and XRGB8888 is blue-green-red in memory; the reorder happens
  inside the stride-aware row copy that is needed anyway, so rendering to a BGRA
  target would save nothing and would fork the headless renderer's format.
- **The flip-completion event is the frame clock.** `DisplayConfig::page_flip`
  flips with `PageFlipFlags::EVENT`, and the next frame waits for
  `Event::PageFlip`. The vblank ioctls are not a fallback: nvidia-drm ships with
  `vblank=0` and answers them with `ENOTSUP`.
- **`GbmBuffer` reaches KMS through PRIME.** gbm 0.18 implements the buffer
  traits of drm 0.14, not 0.15, and a GEM handle is otherwise only readable
  from libgbm's C union. Export as a dma-buf, import on the same device.
- **No keymap library.** evdev reports physical keys; xkbcommon is a C
  library. `platform::input::keymap` types US QWERTY and ignores Caps Lock.

## Open

1. **Device verification.** Mode set, page flip, flip-event delivery, touch
   axis scaling and orientation on a real panel. Do not describe the route as
   working until `kiosk_demo` has run from a TTY.
2. **Cost of the copy**, measured on that device at its native mode. That
   number decides item 3.
3. **Zero-copy presentation.** No safe route exists in wgpu 30 or any crate,
   and Lumina forbids `unsafe`, so zero-copy would be a separate crate owning
   three Vulkan-only calls (UNSAFE_BOUNDARY.md). Item 2's number decides
   whether that crate is worth writing.
4. **Per-frame tree ticking in the kiosk loop.** The demo advances interaction
   animations only. Scroll momentum, overlay and presence animations need the
   same per-frame calls `AppLoop` makes; a DRM counterpart of `AppLoop` is the
   proper home, once item 1 shows what the loop needs.
5. **Hotplug.** `InputProcessor` opens devices once. `InputEvent::DeviceAdded`
   and `DeviceRemoved` are never emitted.
6. **Touchpads** are ignored (`AbsoluteRole::None`): turning pad motion into
   pointer motion is libinput's job. Mice, keyboards, touchscreens and
   absolute pointers work.
7. **Layouts other than US QWERTY.**
8. **VT switching and session handling.** The logind half exists behind
   `platform-logind` (`platform::session`: `LogindSession` for `TakeControl`,
   `TakeDevice` → `OwnedFd`, pause/resume signals; `SessionState` decides what
   each signal means, tested as a table), and `kiosk_demo` uses it when built
   with that feature: devices via `TakeDevice`, pause → release input, stop
   presenting, acknowledge; resume → fresh evdev fds and a full mode set;
   Ctrl+Alt+F*n* → `SwitchTo`. Without the feature or without a session it
   owns the console as before. **Unverified on hardware**: no session has been
   switched away from and back on a screen. seatd systems: the `seatd-client`
   crate, not wired in.

## What hardware proves what

| Hardware | Proves | Does not prove |
|----------|--------|----------------|
| HDMI + USB capacitive touch panel on a desktop GPU no compositor is presenting on, run from a TTY | Mode set, page flip, flip events, evdev multi-touch, the copy's cost on a desktop GPU | ARM64, constrained RAM, embedded GPU drivers |
| Raspberry Pi 4 or 5 plus the same panel | Everything above plus ARM64, RAM budget, V3D via `embedded,gles`, a Buildroot/Yocto image | Nothing further for this story |

The desktop route needs membership in the `video` and `input` groups and a
virtual console. `LUMINA_DRM_CARD=/dev/dri/cardN` picks the GPU for
`kiosk_demo`. A Raspberry Pi 3 or Zero 2 W cannot run it: their GPUs stop at
GLES 2.

## Related documents

- `docs/implementation_plans/DRM_SESSION_HOTPLUG_KEYMAP_PLAN.md` — the plan for
  open items 5, 7 and 8, and a deadline for `wait_for_flip`.
- `docs/analyses/USER_STORY_API_AUDIT.md` — Story 5 rows link back here.
- `docs/reference/CROSS_COMPILATION.md` — build and deploy steps.
- `docs/reference/BUILDROOT_INTEGRATION.md` — Pi 4 image configuration.
