# Unsafe Boundary

Lumina and its sibling crates (lumina-ui, fontdf, lumina-builder,
lumina-devtools, cargo-ship) contain no `unsafe`: each sets
`unsafe_code = "forbid"` in its `Cargo.toml` `[lints.rust]` table, which covers
every target and cannot be lifted by an `#[allow]`. Dependencies may use
`unsafe` internally; our code calls only their safe functions. Work that has
no safe route goes into a separate crate that owns the `unsafe` behind a safe,
typed API (CONTRIBUTING.md, *Unsafe Code*).

This document records, for every place the question has come up, whether an
existing crate covers it safely or what a crate of ours would have to own.
Versions were checked on 2026-09-21.

## Summary

| Need | Covered safely by | Unsafe we would own |
|---|---|---|
| DRM/KMS session and VT switching | logind over D-Bus with our own `zbus` proxy; seatd via `seatd-client` | none |
| DRM dumb buffers, PRIME, page flips, master | `drm` 0.15 | none |
| evdev devices from session fds | `evdev` 0.13 (`Device::from_fd(OwnedFd)`) | none |
| Zero-copy wgpu → KMS scanout | nothing | 3 calls (below) |
| macOS transactional present, window chrome & OS services | `crates/lumina-macos-shell` (`unsafe_code = "deny"`, no exported `unsafe fn`) | 10 narrow AppKit/UN calls (below) |
| Native menu bar on macOS | `muda` (`init_for_nsapp`) | none; planned, macOS only |
| macOS display preferences | `objc2-app-kit` / `objc2-foundation` 0.3 reads, taken every frame | none; a live subscription would own 3 calls (below), not built by decision |
| Windows display preferences | `windows` 0.62: WinRT `UISettings` and `AccessibilitySettings` reads and change events | none |
| Linux & Windows desktop notifications | Linux: `zbus` 5.19 (`org.freedesktop.Notifications` D-Bus); Windows: `windows` 0.62 (WinRT `XmlDocument` & `ToastNotificationManager`) directly inside `lumina` | none |
| Native menu bar on Windows | nothing | 1 call (below); not built, by decision |
| Android entry point (`android_main`) | nothing | 1 attribute, in a macro crate |
| Android JNI: JavaVM | `jni` 0.22 `JavaVM::singleton()` | none |
| Android JNI: native-method registration | `jni` 0.22 `bind_java_type!` | none |
| iOS UIKit: safe-area insets, `UIScene` lifecycle, `UITraitCollection` preferences, VoiceOver/UIAccessibility helpers, haptics, `UIPasteboard`, share sheet, and native pickers | `crates/lumina-ios-platform` (`unsafe_code = "deny"`, no exported `unsafe fn`); iOS accessibility tree (`UIAccessibilityContainer` / `UIAccessibilityElement` / `UITextInput` / live notifications) covered safely by `accesskit_winit` 0.34.3 (`accesskit_ios` 0.3.0) | `ui_view` ref cast, main-thread dispatch, early-startup `sharedApplication` check, `UITraitCollection`/`UIColor`/`UIPasteboard`/`UIActivityViewController`/`UIAccessibilityPostNotification` UIKit calls, and ObjC delegate classes (`LuminaIosSceneDelegate`, `LuminaDocumentPickerDelegate`, `LuminaImagePickerDelegate`) |
| Android JNI: `WindowInsets`, `moveTaskToBack`, `Configuration` / Material You preferences, TalkBack accessibility (`accesskit_android` 0.10.0), SAF document/photo pickers, haptics, `ClipboardManager`, and Share Sheet | `crates/lumina-android-platform` (`unsafe_code = "deny"`, no exported `unsafe fn`) | 1 call (`with_activity`'s `env.as_cast_raw`), shared by every module (including TalkBack & SAF pickers); plus 1 call in `android-text-input` |
| Killing a process group (devtools) | `nix` 0.30 `killpg` | none |
| Persistent mapped GPU buffers | wgpu `Queue::write_buffer_with` | none |
| Memory-mapped font files | reading the file instead | none |

## Linux: sessions and VT switching

After `TakeControl`, logind puts the VT into graphics mode, disables the
kernel keyboard, owns VT switching, and drops and restores DRM master around
`PauseDevice`/`ResumeDevice`. No `VT_SETMODE`, `KDSETMODE` or `KDSKBMODE`
ioctl is needed, so the `nix` ioctl route (whose macros generate `unsafe fn`)
is not taken. With the kernel keyboard off, Ctrl+Alt+F*n* is ours to map to
`Seat.SwitchTo`.

- `logind-zbus` 5.3.2 covers `TakeControl`, `SwitchTo` and the pause/resume
  signals safely, but its `TakeDevice` result exposes the fd only as `RawFd`.
  `platform::session` (feature `platform-logind`) declares its own
  `#[zbus::proxy]` returning `(zvariant::OwnedFd, bool)` instead;
  `zvariant::OwnedFd` converts to `std::os::fd::OwnedFd` safely, and the
  `ResumeDevice` signal's fd is deserialized the same way.
- `saddle` 0.1.2 is a safe logind client returning `OwnedFd`, tokio-only.
- `libseat` 0.2.4 has a safe API but links C libseat. For seatd systems
  without systemd, `seatd-client` (lumina-rs/seatd-client, 2026-09-21) speaks
  seatd's protocol in Rust over `rustix`'s safe `recvmsg`, with `unsafe`
  forbidden; it is tested against a scripted server, not yet a live seatd.
- `rustix` 1.1 has no VT/KD ioctl wrappers; its generic `ioctl` is `unsafe`.

## Linux: zero-copy presentation

No safe route exists in wgpu 30.0.1 or any crate.
`SurfaceTargetUnsafe::Drm` goes through `create_surface_unsafe`, drives the
mode set itself through VK_KHR_display (bypassing our `DrmPresenter`), and is
reported not to work on V3DV (wgpu #8427). Importing a scanout buffer as a
texture is `unsafe` at every step, and wgpu has no memory-import API
(wgpu #2320, open since 2021). smithay's renderers are GLES-only with `unsafe`
constructors.

A crate of ours would own three calls, Vulkan only:
`Device::as_hal::<Vulkan>`, `vulkan::Device::texture_from_dmabuf_fd` on a
dma-buf exported from a GBM scanout buffer, and `create_texture_from_hal`. Its
safety contract: fd, modifier, stride and offset describe the buffer, and the
buffer outlives the texture. The GLES backend has no dma-buf import, so a GLES
path would need raw EGL interop — a much larger surface. The copy path stays
until the copy's measured cost on the target device justifies this crate
(EMBEDDED_DRM_ROUTE_STATUS.md, item 3).

## macOS: transactional present

`objc2-app-kit` / `objc2-quartz-core` 0.3.2 expose `NSView::layer`,
`NSView::setLayer`, `NSView::inLiveResize`, `NSWindow::inLiveResize`, and
`CAMetalLayer::setPresentsWithTransaction` as safe methods, while
`CALayer::sublayers` and turning `AppKitWindowHandle::ns_view` into `&NSView`
are `unsafe`.

Spiked on macOS 27 (2026-12-23): replacing a layer-backed `NSView`'s backing
layer with `view.setLayer(Some(&metal_layer))` turns the view layer-hosting —
`metal_layer.delegate` becomes `nil`, `metal_layer.contentsScale` drops to
`1.0` on 2× Retina displays, and `NSView::drawRect:` stops firing (`0` calls on
resize/`setNeedsDisplay`), breaking `winit`'s redraw callbacks and discarding
`raw-window-metal`'s `ObserverLayer` bounds/scale KVO.

Therefore `wgpu-hal` / `raw-window-metal`'s sublayer stays untouched and
`crates/lumina-macos-shell` (`unsafe_code = "deny"`, zero exported `unsafe fn`)
isolates the narrow `unsafe` calls behind safe functions:
- `AppKitWindowHandle::ns_view` → `&NSView` (main-thread-checked, bounded to the
  borrowed `&impl HasWindowHandle`);
- `CALayer::sublayers` (read-only traversal to locate `CAMetalLayer` sublayers
  alongside root `CAMetalLayer` hosts);
- `NSView::superview` (main-thread-checked strong retain of the view's parent
  used to place behind-window `NSVisualEffectView` vibrancy strictly below
  `WinitView` in `NSThemeFrame` and to reposition standard traffic-light buttons
  inside `NSTitlebarView` / `NSTitlebarContainerView`).

All other macOS window chrome calls (`NSWindow::setStyleMask`,
`setTitlebarAppearsTransparent`, `setTitleVisibility`,
`setMovableByWindowBackground`, `standardWindowButton`, `setOpaque`,
`setBackgroundColor`, `setLevel`, `setCollectionBehavior`, `setHidesOnDeactivate`,
`setHasShadow`, `NSVisualEffectView`, `NSView::addSubview_positioned_relativeTo`,
`CALayer::setCornerRadius`, `CALayer::setOpaque`) are safe methods in
`objc2-app-kit` / `objc2-quartz-core` 0.3.2.

### macOS: OS data exchange & services (`pasteboard`, `drag`, `spellcheck`, `notifications`)

`crates/lumina-macos-shell` also isolates the narrow `unsafe` sites required for
Phase 2 macOS OS services behind safe, panic-free Rust APIs (still zero
exported `unsafe fn`, `unsafe_code = "deny"`):
- `pasteboard.rs`: reading the immutable AppKit `extern "C"` UTI constants
  (`NSPasteboardTypeString`, `NSPasteboardTypeHTML`, `NSPasteboardTypeRTF`,
  `NSPasteboardTypePNG`, `NSPasteboardTypeFileURL`); all `NSPasteboard`,
  `NSPasteboardItem`, `NSData`, and `NSURL` reads and writes are safe.
- `drag.rs`: `define_class!` for the main-thread-only `LuminaDraggingSource`
  (`NSObject` + `NSDraggingSource`) + `msg_send![super(this), init]`, reading
  `NSPasteboardTypeString` / `NSPasteboardTypeURL`, and
  `NSDraggingItem::setDraggingFrame_contents` passing a live `NSImage`;
  `NSView::beginDraggingSessionWithItems_event_source`, `NSEvent`, and `NSImage`
  are safe.
- `spellcheck.rs`: `NSSpellChecker::checkSpellingOfString_startingAt_language_wrap_inSpellDocumentWithTag_wordCount`
  passing `word_count = std::ptr::null_mut()` (nullable per AppKit docs);
  `guessesForWordRange_inString_language_inSpellDocumentWithTag`, `learnWord`,
  and `ignoreWord_inSpellDocumentWithTag` are safe.
- `notifications.rs`: dereferencing the `NonNull<UNNotificationSettings>` and
  non-null `*mut NSError` pointers supplied by `UNUserNotificationCenter`'s
  completion handlers inside `block2::RcBlock`; `NSBundle::bundleIdentifier`,
  `UNUserNotificationCenter::currentNotificationCenter`,
  `UNMutableNotificationContent`, `UNNotificationRequest`, and
  `UNNotificationSound` are safe.

`lumina` itself remains `unsafe_code = "forbid"`.

## macOS: display preferences

The reads are safe in `objc2-app-kit` / `objc2-foundation` 0.3.2:
`NSWorkspace::sharedWorkspace` and its
`accessibilityDisplayShould{ReduceMotion,ReduceTransparency,IncreaseContrast}`,
and `NSUserDefaults::standardUserDefaults().stringForKey` for
`AppleInterfaceStyle`. Learning of a change is not: observing
`NSWorkspaceAccessibilityDisplayOptionsDidChangeNotification` takes reading the
name (an `extern static`), `NSNotificationCenter::addObserverForName_object_queue_usingBlock`
(its block must be sendable) and `removeObserver`, all `unsafe`. winit offers
nothing to ride on: it drops appearance changes that differ only in contrast.

Decided 2026-10-28: no subscription. The renderer takes a reading on every
frame and when the window gains focus, is shown or changes theme; a reading
costs about 0.5 µs on an M4. Checked 2026-10-30 on macOS 27.0.1 with a demo
running: each switch reached the renderer within a frame with nothing
observing the notification. What it misses: an app that is idle and unfocused
while the user flips a switch beside it updates when it is next focused or
drawn. A crate of ours would own the three calls above to remove that.

## Native menu bar

muda (0.17 through 0.20.0) attaches to Windows only through
`unsafe fn init_for_hwnd(hwnd: isize)` and its siblings; no crate attaches a
native bar through `HasWindowHandle`. winit's safe `with_menu(HMENU)` loses
`WM_COMMAND`, so clicks never arrive. macOS is safe (`init_for_nsapp`); Linux
has no winit-compatible native bar. Lumina ships no native menu bar;
lumina-ui draws its own menus. A native bar on Windows would mean a crate of
ours owning the one `init_for_hwnd` call, given an HWND from the runner's own
live window.

That crate is not built, by decision (2026-09-22). Only macOS needs a native
bar: the screen-top menu bar is where Mac users look for an app's commands,
and a menu drawn inside the window does not replace it. On Windows and Linux
a menu bar is part of the window, and lumina-ui's drawn `MenuBar` fills that
role. The macOS bar is planned in lumina-ui
`docs/implementation_plans/MACOS_NATIVE_MENU_BAR_PLAN.md`, and it needs no
`unsafe`.

## iOS

`crates/lumina-ios-platform` (`unsafe_code = "deny"`, zero exported `unsafe fn`)
owns every UIKit FFI boundary so `lumina` stays `unsafe_code = "forbid"`. All
UIKit interactions serialize synchronously onto the main thread via
`ios_util::run_on_main` (inline when already on the main thread, otherwise
`DispatchQueue::main().exec_sync` with `MainThreadMarker::new_unchecked`):

- **Window pointer & main-thread bridge (`src/ios_util.rs`, `src/lib.rs`):**
  `SendUiViewPtr` (`unsafe impl Send`) transports a borrowed `UIView` pointer
  across synchronous main-thread dispatch while `&impl HasWindowHandle` stays
  alive on the caller's stack; `try_shared_application` calls
  `+[UIApplication sharedApplication]` via `msg_send!` so pre-`UIApplicationMain`
  reads return `None` instead of panicking on NULL; `LuminaIosSceneDelegate`
  (`define_class!`) forwards `UIScene` activation/deactivation via
  `NSNotificationCenter`.
- **VoiceOver / UIKit accessibility (`src/a11y.rs` + `accesskit_ios` 0.3.0):**
  The UIKit accessibility tree (`UIAccessibilityContainer`, `UIAccessibilityElement`,
  `UITextInput` surrogate, `accessibilityHitTest:withEvent:`, traits, actions,
  and live-region notifications) is covered safely by `accesskit_winit` 0.34.3
  → `accesskit_ios` 0.3.0 (compatible with `winit` 0.30, coexists cleanly with
  `objc2` 0.6 / `objc2-ui-kit` 0.3.2, keeps `lumina` `unsafe_code = "forbid"`,
  and neither swizzles `WinitApplicationDelegate` nor touches `WinitView`'s
  `CAMetalLayer`). `crates/lumina-ios-platform/src/a11y.rs` exposes direct
  VoiceOver/assistive-technology status queries (`UIAccessibilityIsVoiceOverRunning`,
  `SwitchControl`, `SpeakScreen`, `AssistiveTouch` — all safe in `objc2-ui-kit`
  0.3.2) and `UIAccessibilityPostNotification` (`AnnouncementNotification` with
  an `NSAttributedString` carrying `UIAccessibilitySpeechAttributeAnnouncementPriority`,
  `LayoutChangedNotification`, and `ScreenChangedNotification`) synchronously on
  the main thread.
- **`UITraitCollection` & `UIAccessibility` preferences (`src/traits.rs`):**
  reads `UITraitCollection::{currentTraitCollection, userInterfaceStyle,
  accessibilityContrast, preferredContentSizeCategory}` (marked `unsafe` in
  `objc2-ui-kit 0.3.2` for non-atomic property access) and resolves `UIColor`
  components via `getRed:green:blue:alpha:` into stack-allocated `CGFloat`
  out-pointers; `UIAccessibilityIsReduceMotionEnabled`,
  `UIAccessibilityIsReduceTransparencyEnabled`,
  `UIAccessibilityDarkerSystemColorsEnabled`, and
  `UIApplication::preferredContentSizeCategory` are safe calls.
- **Haptics (`src/haptics.rs`):** zero direct `unsafe` — calls safe
  `UIImpactFeedbackGenerator`, `UISelectionFeedbackGenerator`, and
  `UINotificationFeedbackGenerator` methods inside `run_on_main`.
- **Clipboard (`src/clipboard.rs`):** reads/writes `UIPasteboard::generalPasteboard()`
  non-atomic properties (`string`, `setString:`, `URL`, `setURL:`, `image`,
  `setImage:`, `setItems:`) exclusively on the main thread.
- **Share sheet (`src/share.rs`):** dereferences the borrowed `UIView` pointer
  and calls `UIActivityViewController::initWithActivityItems_applicationActivities`
  with validated `NSString` / `NSURL` items; iPad `UIPopoverPresentationController`
  anchoring (`sourceView`, `sourceRect`, `permittedArrowDirections`) and
  `presentViewController:animated:completion:` are safe calls.
- **Document & photo pickers (`src/pickers.rs`):** registers main-thread-only
  `LuminaDocumentPickerDelegate` (`UIDocumentPickerDelegate`) and
  `LuminaImagePickerDelegate` (`UINavigationControllerDelegate` +
  `UIImagePickerControllerDelegate`) via `define_class!`, initializes them via
  `msg_send![super(this), init]`, reads immutable `UIImagePickerController*`
  info dictionary key statics, and calls `UIImagePickerController::setDelegate:`.
  Active delegates and `FnOnce` callbacks are retained in a main-thread map
  keyed by delegate address and removed on first completion/cancel so they
  cannot leak or double-fire.

## Android

The entry point is `#[unsafe(no_mangle)] fn android_main(app: AndroidApp)`;
`unsafe_code` rejects the attribute, and android-activity 0.6.1 ships no
macro for it. A `macro_rules!` exported from another crate that expands to the
attribute passes the lint in the calling crate (checked with rustc 1.98.1), so
the entry point belongs in a small macro crate that owns it.

android-text-input (jni 0.22.4, android-activity 0.6.1, MSRV 1.85) is the split
crate that owns the Android JNI boundary. Its public API takes `&AndroidApp`
and exports no `unsafe fn`:

- **JavaVM:** `JavaVM::singleton()`, safe; android-activity initializes it
  before `android_main`, and both crates resolve to the same jni 0.22.
- **Natives:** the shim classes are `bind_java_type!` bindings. Each Rust
  implementation is type-checked against its Java signature at compile time,
  and looking the binding up through the DEX class loader registers it; the
  `unsafe` `register_native_methods` call is jni's, inside the macro.
- **Activity:** android-activity exposes only
  `activity_as_ptr() -> *mut c_void`, so one `as_cast_raw` stays in
  `dex::activity_of`, behind a safe signature that borrows the `AndroidApp`
  whose documented contract keeps the reference valid. It is the crate's only
  `unsafe` (`unsafe_code = "deny"`, one local `#[allow]`).
- **Platform bridge (`crates/lumina-android-platform`):** carries
  `unsafe_code = "deny"` and zero exported `unsafe fn`, with **only 1 narrow
  `unsafe` site** in the entire crate — `android_impl::with_activity`'s
  `env.as_cast_raw::<Global<JObject>>(&raw)` borrowing `AndroidApp`'s Activity
  global reference for the duration of an attached JNI call and clearing any
  pending `JavaException`. Every Android Activity bridge (`window_insets`,
  `move_task_to_back`, `preferences` for `Configuration` / `Settings.Global` /
  `Settings.Secure` / Material You accent, `a11y` for `AccessibilityManager`
  status/announcements + `accesskit_android` 0.10.0 `InjectingAdapter` on
  `NativeActivity`'s full-viewport `android.R.id.content` container, `pickers` for embedded-DEX
  `PickerFragment` SAF `ACTION_OPEN_DOCUMENT` & `ACTION_PICK_IMAGES` via safe
  `ByteBuffer.wrap` + `jni 0.22` `bind_java_type!`, `haptics` for
  `DecorView.performHapticFeedback`, `clipboard` for `ClipboardManager` /
  `ClipData`, and `share` for `Intent.ACTION_SEND` + `Intent.createChooser`)
  reuses that single helper with **zero additional `unsafe` blocks**, keeping
  `lumina` `unsafe_code = "forbid"`.
- **Not covered:** a custom activity outside android-activity. No crate hands
  out a typed Activity, and taking a raw pointer would put `unsafe` back in
  the public API.

## Enforcement gaps

- `unsafe_code` does not see unsafe produced by another crate's macro, so the
  lint alone does not prove a crate is free of it; review of new macro
  dependencies does.
- A `#[cfg(target_os = ...)]` arm is compiled only by CI jobs on that OS. CI
  runs Linux (check, clippy, tests, feature matrix), wasm, and Windows (check
  and clippy); macOS arms are compiled by no job.
