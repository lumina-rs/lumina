# DRM Route: Flip Deadline, Input Hotplug, Session Handling, Keyboard Layouts

**Status:** not started. Written as a handover when the DRM/KMS route first
built (`docs/analyses/EMBEDDED_DRM_ROUTE_STATUS.md`). It covers items 5, 7 and
8 of that note's "Open" list, plus one defect found while planning them. None
of this blocks running the route on a device, and none of it is the DRM
counterpart of `AppLoop`, which waits until a device run shows what that loop
needs.

Standing constraints, because they decide two of the designs below: no
`unsafe`, no panics, no C dependencies in core, and input tests written as the
raw event sequences the kernel produces (`tests/platform/linux.rs`), never as
hand-built `InputEvent`s.

Read first: `src/platform/input/{processor,decoder,keymap}.rs`,
`src/layout/view_tree_evdev.rs`, `src/platform/drm/{modesetting,presenter}.rs`.

## Order

1. Flip deadline — small, and useful on its own.
2. Hotplug — self-contained; settles the `nix` dependency.
3. Session handling — largest; reuses hotplug's cancel path.
4. Keyboard layouts — independent of the rest, but a dependency decision, so
   raise it early and build it last.

## 0. The `nix` dependency has no user

`platform-drm = ["drm", "drm-fourcc", "evdev", "nix"]`, with `nix` features
`ioctl, mman, fs`. Nothing in `src/`, `examples/` or `tests/` imports it. Steps
1 and 2 can give it a job (`poll`, `inotify`); if they end up not using it, it
leaves the feature list. It does not stay both unused and mis-featured.

## 1. `wait_for_flip` needs a deadline

`DisplayConfig::wait_for_flip` blocks in `receive_events()` until
`Event::PageFlip` arrives. If the event never comes, the caller hangs with no
error: one frame on screen, then silence. Two ways that happens:

- a driver that accepts the flip and never delivers the event;
- DRM master revoked while a flip is pending (section 3), where the pause
  handler would then hang behind the wait.

Poll the DRM fd with a deadline and return a `DrmError` when it passes. `nix`
with its `poll` feature does it; so does `rustix`, which `drm` already pulls
in. Pick one by which is already justified after section 0.

The deadline is a diagnosis, not a recovery: the error must say the flip event
did not arrive, so a device run that hits it reports the real problem. Do not
fall back to the vblank ioctls — nvidia-drm ships `vblank=0` and answers them
with `ENOTSUP`; the flip event stays the frame clock.

A few refresh intervals is too tight for a display waking from DPMS; start at
one second and let the device run correct it.

## 2. Input hotplug

**Today.** `InputProcessor::new` scans `/dev/input` once.
`InputEvent::DeviceAdded` and `DeviceRemoved` exist and are never emitted. An
unplugged device makes `fetch_events` return an error that `poll` skips
forever; the dead `OpenDevice` stays in the map.

### Removal

In `poll`, tell `WouldBlock` (nothing to read) from every other error. On
`ENODEV`, drop the device and emit `DeviceRemoved`.

A device that vanishes mid-gesture never sends its lift. For each contact it
had down, emit `Touch { state: Cancel }`; for each held mouse button, a
release. Without the cancel the tree's `active_touch` stays claimed and every
later tap is ignored. `ViewTree::handle_touch` already handles
`TouchPhase::Cancelled`; `EvdevDecoder` needs a way to report what it is
holding (`contacts()` covers touches; held buttons are not tracked yet).

Write this test first: a decoder with a finger down, the device goes away, the
tree receives a cancel, and the next tap on another device clicks.

### Addition

Watch `/dev/input` for `IN_CREATE` and `IN_ATTRIB`, non-blocking, since `poll`
runs inside the render loop. `nix`'s `inotify` feature provides it. (The
`inotify` crate is in the lock file only through `notify`, a desktop feature.)

A node usually appears before udev sets its permissions, so `EACCES` on
`IN_CREATE` is normal: retry on the `IN_ATTRIB` that follows, and do not report
an error. An image with no udev creates nodes through devtmpfs with their final
permissions, and then `IN_CREATE` alone has to suffice. Handle both.
**Unverified:** that `IN_ATTRIB` reliably follows on every udev setup.

`InputProcessor::open_device` already classifies the role and sets
`O_NONBLOCK`; reuse it. `evdev::enumerate()` exists but swallows open errors,
which `new` needs in order to report `PermissionDenied`, so the hand-rolled
scan stays.

### Testability

Split the pure part out the way `EvdevDecoder` was: given the set of known
paths, a directory event and an open result, which `InputEvent`s come out and
which devices are kept. The fd work stays thin. An `--ignored` test can create
a virtual device with `evdev::uinput`; it needs write access to `/dev/uinput`.

## 3. VT switching and session handling

**Today.** `platform::session` (feature `platform-logind`, 2026-09-21) has the
D-Bus half — `LogindSession` with our own proxies, `TakeDevice` returning an
`OwnedFd`, signals forwarded from a thread over a channel — and the pure
`SessionState` machine with its table of actions. `DrmDevice::from_fd` and
`InputProcessor::empty`/`add_device` take the descriptors it hands out.
`kiosk_demo` wires it in behind the same feature (`examples/platform/kiosk_demo/session.rs`):
TakeDevice for the card and every evdev node, pause → `clear_pressed` +
acknowledge + no frames, resume → `add_device` with the fresh fd and
`DrmPresenter::require_mode_set`, Ctrl+Alt+Fn → `SwitchTo`. Not yet run on
a TTY; until it has been, VT switching is not to be described as working.

### Why not the VT ioctls

The classic route is `VT_SETMODE` / `VT_RELDISP` on the tty with
`SIGUSR1`/`SIGUSR2`. `nix`'s ioctl macros generate `unsafe fn`, and `rustix`
has no VT ioctls, so that route needs `unsafe`, which Lumina forbids. logind
does the same work after `TakeControl` (docs/analyses/UNSAFE_BOUNDARY.md).

### logind over D-Bus

`zbus` is already in the lock file, but only through `accesskit_unix` and
`rfd`, both desktop features. Here it becomes a direct dependency behind its
own feature — say so when proposing it. On `org.freedesktop.login1.Session`:

- `TakeControl(false)`, then `TakeDevice(major, minor)`, returns an fd for a
  DRM or evdev node, already authorised. This removes the `video` / `input`
  group requirement. `DrmDevice` and `InputProcessor` therefore need
  constructors that take an `OwnedFd` beside the ones that take a path.
- The `PauseDevice` signal: stop rendering, stop reading input, answer
  `PauseDeviceComplete`. logind revokes DRM master and evdev access itself.
- `ResumeDevice` delivers a **fresh** fd for evdev nodes; the old one is dead.
  On resume, redo the full mode set (`set_framebuffer`, not `page_flip`): the
  other session changed the CRTC.
- On pause, everything held is released: keys, buttons, touches. This is
  section 2's cancel path.
- Switching away is `Seat.SwitchTo(n)`. With the keyboard taken through
  logind the kernel's own VT hotkeys no longer fire, so something must map
  Ctrl+Alt+Fn to that call.

### Without logind

A Buildroot kiosk may have no systemd. When the system bus or the session is
absent, the route degrades to today's behaviour — own the console, no
switching — and must still start. `drm::Device::acquire_master_lock` /
`release_master_lock` exist in drm 0.15 for that path.

`seatd` is the non-systemd equivalent. Its client library is C; its wire
protocol is small, and `seatd-client` (lumina-rs/seatd-client, 2026-09-21)
speaks it in Rust with no `unsafe`. Not wired in.

### Testing

The session state machine is pure and is tested as one: active → pausing →
paused → resuming, which calls are legal in each state, what gets cancelled on
the way out, and that resume forces a mode set. The D-Bus half can only be
checked on a real logind session from a TTY. Do not describe VT switching as
working until a session has been switched away from and back on a screen.

## 4. Keyboard layouts

**Today.** `keymap::char_from_evdev` hardcodes US QWERTY and ignores Caps Lock.
No AltGr, dead keys, compose or NumLock. `key_from_evdev` (physical key →
`Key`) is layout-independent on purpose — it matches winit's `PhysicalKey`
path, which is what shortcuts use — and stays as it is.

### The missing primitive

An XKB implementation. libxkbcommon is C. Two pure-Rust candidates exist;
neither was evaluated beyond what is written here:

- `kbvm` (MIT/Apache, rust-version 1.85): an implementation of the XKB
  specification, with a `compose` feature. It has a handful of internal
  `unsafe` uses to read, and it depends on `quick-xml`, `serde`, `hashbrown`,
  `indexmap` and a proc-macro crate — weigh that against the
  minimal-dependencies rule.
- `xkbcommon-rs`: "a port of libxkbcommon in safe Rust". Not inspected.

This is the largest dependency the embedded profile would carry. It goes to
the project lead before it goes into `Cargo.toml`.

### Constraints

- **Keymap data.** Both crates presumably compile keymaps from
  xkeyboard-config's files in `/usr/share/X11/xkb`, which an embedded image
  may not ship. Find out whether a keymap can be compiled at build time or
  embedded as a string. If not, the profile gains a documented data
  requirement.
- **Own feature.** `embedded-minimal` must not pay for it, and the US table
  stays as the fallback when the feature is off: a kiosk whose only keyboard
  is a barcode scanner or a numeric pad has no use for XKB.
- **One source of modifier truth.** The integration point is
  `handle_evdev_event`'s `KeyPress` arm. With XKB it feeds the keycode (evdev
  code + 8, the X offset) into the state machine and dispatches each resulting
  character as `KeyEvent::char`; `HeldModifiers` is then derived from XKB
  state, not tracked beside it.
- **Layout selection.** `ViewTree` is the wrong owner for layout names. The
  keymap is built by whoever owns input setup and handed to the tree. The
  kernel has no notion of a layout; a kiosk names one explicitly, a desktop
  reads `XKB_DEFAULT_LAYOUT`.
- **Compose is separable.** Decide whether dead keys and compose are in scope
  before starting, not halfway through.

### Tests

Raw key sequences through the decoder into a focused view, like
`typing_reaches_the_focused_view_with_shift_applied`: on `de`, `KEY_Y` types
`z` and AltGr+Q types `@`; Caps Lock; with compose in scope, a dead key then a
vowel. Focus the view through Tab dispatch, as that test does.

## When it lands

- Strike items 5, 7 and 8 in `docs/analyses/EMBEDDED_DRM_ROUTE_STATUS.md` as
  each closes. If logind is the route, "no logind, no VT switching" becomes a
  stated limitation there.
- `kiosk_demo`'s header: group membership is needed only without logind.
- Move this plan to `docs/completed/` and keep it true.
